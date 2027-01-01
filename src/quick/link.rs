//! One encrypted Quick Share connection: UKEY2 key exchange, sealed frames, payloads in chunks.
use super::wire::*;
use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use p256::elliptic_curve::sec1::{FromEncodedPoint, ToEncodedPoint};
use p256::{ecdh::diffie_hellman, EncodedPoint, FieldBytes, NonZeroScalar};
use prost::Message;
use sha2::{Digest, Sha256, Sha512};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_FRAME: u32 = 5 << 20;
const CIPHER: i32 = 100; // P256_SHA512
const NEXT: &str = "AES_256_CBC-HMAC_SHA256";
const KEEP_ALIVE: Duration = Duration::from_secs(10);

/// What the person decided about a running transfer.
pub const ACCEPT: u8 = 1;
pub const STOP: u8 = 2;
pub type Wish = Arc<AtomicU8>;

#[derive(Debug, PartialEq)]
pub enum Stop {
    Cancelled,
    Declined,
    Failed(String),
}

impl From<&str> for Stop {
    fn from(why: &str) -> Self {
        Stop::Failed(why.into())
    }
}
impl From<std::io::Error> for Stop {
    fn from(e: std::io::Error) -> Self {
        Stop::Failed(e.to_string())
    }
}
impl From<prost::DecodeError> for Stop {
    fn from(_: prost::DecodeError) -> Self {
        "unreadable message".into()
    }
}

pub enum Event {
    Share(ShareV1),
    /// Part of a payload listed in `Link::files`.
    Part { id: i64, offset: i64, body: Vec<u8>, last: bool },
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    getrandom::fill(&mut b).expect("Windows random numbers");
    b
}

pub fn id() -> i64 {
    i64::from_le_bytes(random())
}

fn read_frame(s: &mut TcpStream) -> Result<Vec<u8>, Stop> {
    let mut size = [0; 4];
    s.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size);
    if size > MAX_FRAME {
        return Err("message too large".into());
    }
    // Grows with what really arrives, not with what the header claims.
    let mut frame = vec![];
    if s.take(size.into()).read_to_end(&mut frame)? < size as usize {
        return Err("connection closed".into());
    }
    Ok(frame)
}

fn write_frame(s: &mut TcpStream, frame: &[u8]) -> Result<(), Stop> {
    let mut all = Vec::with_capacity(frame.len() + 4);
    all.extend((frame.len() as u32).to_be_bytes());
    all.extend(frame);
    Ok(s.write_all(&all)?)
}

pub fn frame(v1: FrameV1) -> Frame {
    Frame { version: Some(1), v1: Some(v1) }
}

fn accepted() -> Frame {
    let os = Some(Os { kind: Some(3) }); // Windows
    frame(FrameV1 {
        kind: Some(2),
        response: Some(Response { status: Some(0), response: Some(1), os }),
        ..Default::default()
    })
}

fn check_accepted(raw: &[u8]) -> Result<(), Stop> {
    let v1 = Frame::decode(raw)?.v1.unwrap_or_default();
    match v1.response {
        Some(r) if v1.kind == Some(2) && r.response == Some(1) => Ok(()),
        Some(_) => Err(Stop::Declined),
        None => Err("unexpected answer".into()),
    }
}

/// Java's BigInteger bytes: no leading zeros, except one where the number would look negative.
fn signed(b: &[u8]) -> Vec<u8> {
    let b = &b[b.iter().take_while(|b| **b == 0).count()..];
    let mut out = if b.first().is_none_or(|b| *b > 127) { vec![0] } else { vec![] };
    out.extend(b);
    out
}

fn unsigned(b: &[u8]) -> Result<FieldBytes, Stop> {
    let b = &b[b.iter().take_while(|b| **b == 0).count()..];
    let mut out = FieldBytes::default();
    let start = 32usize.checked_sub(b.len()).ok_or("bad public key")?;
    out[start..].copy_from_slice(b);
    Ok(out)
}

struct Secret(NonZeroScalar);

impl Secret {
    fn new() -> Self {
        // Almost every 32 random bytes are a valid key; the rest are drawn again.
        loop {
            if let Some(k) = NonZeroScalar::from_repr(random::<32>().into()).into() {
                return Secret(k);
            }
        }
    }

    fn public(&self) -> Vec<u8> {
        let p = p256::PublicKey::from_secret_scalar(&self.0).to_encoded_point(false);
        let point = Point { x: p.x().map(|x| signed(x)), y: p.y().map(|y| signed(y)) };
        PublicKey { kind: Some(1), p256: Some(point) }.encode_to_vec()
    }

    fn shared(&self, theirs: &[u8]) -> Result<[u8; 32], Stop> {
        let p = PublicKey::decode(theirs)?.p256.ok_or("bad public key")?;
        let (x, y) = (unsigned(&p.x.unwrap_or_default())?, unsigned(&p.y.unwrap_or_default())?);
        let point = EncodedPoint::from_affine_coordinates(&x, &y, false);
        // Refuses points that are not on the curve.
        let key = Option::<p256::PublicKey>::from(p256::PublicKey::from_encoded_point(&point)).ok_or("bad public key")?;
        Ok(Sha256::digest(diffie_hellman(self.0, key.as_affine()).raw_secret_bytes()).into())
    }
}

fn derive(secret: &[u8], salt: &[u8], info: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    Hkdf::<Sha256>::new(Some(salt), secret).expand(info, &mut out).expect("32 bytes fit");
    out
}

/// The four digits both screens show.
fn code(auth: &[u8]) -> String {
    let (mut hash, mut factor) = (0i32, 1i32);
    for b in auth {
        hash = (hash + i32::from(*b as i8) * factor) % 9973;
        factor = factor * 31 % 9973;
    }
    format!("{:04}", hash.abs())
}

struct Key {
    aes: [u8; 32],
    mac: [u8; 32],
    sequence: i32,
}

impl Key {
    fn new(next: &[u8], side: &str) -> Self {
        let side = derive(next, &Sha256::digest("D2D"), side.as_bytes());
        let salt = Sha256::digest("SecureMessage");
        Key { aes: derive(&side, &salt, b"ENC:2"), mac: derive(&side, &salt, b"SIG:1"), sequence: 0 }
    }

    fn signature(&self) -> Hmac<Sha256> {
        Mac::new_from_slice(&self.mac).expect("any length works")
    }

    fn seal(&mut self, f: &Frame) -> Vec<u8> {
        self.sequence += 1;
        let inner = Numbered { message: Some(f.encode_to_vec()), sequence: Some(self.sequence) }.encode_to_vec();
        let iv: [u8; 16] = random();
        let body = cbc::Encryptor::<aes::Aes256>::new(&self.aes.into(), &iv.into()).encrypt_padded_vec_mut::<Pkcs7>(&inner);
        let header = Header {
            signature: Some(1),
            encryption: Some(2),
            iv: Some(iv.into()),
            metadata: Some(Metadata { kind: Some(13), version: Some(1) }.encode_to_vec()),
        };
        let content = Content { header: Some(header), body: Some(body) }.encode_to_vec();
        let signature = self.signature().chain_update(&content).finalize().into_bytes().to_vec();
        Sealed { content: Some(content), signature: Some(signature) }.encode_to_vec()
    }

    fn open(&mut self, raw: &[u8]) -> Result<Frame, Stop> {
        let s = Sealed::decode(raw)?;
        let content = s.content.unwrap_or_default();
        self.signature()
            .chain_update(&content)
            .verify_slice(&s.signature.unwrap_or_default())
            .map_err(|_| "a message was changed on the way")?;
        let content = Content::decode(&*content)?;
        let iv: [u8; 16] =
            content.header.unwrap_or_default().iv.unwrap_or_default().try_into().map_err(|_| "unreadable message")?;
        let inner = cbc::Decryptor::<aes::Aes256>::new(&self.aes.into(), &iv.into())
            .decrypt_padded_vec_mut::<Pkcs7>(&content.body.unwrap_or_default())
            .map_err(|_| "unreadable message")?;
        let inner = Numbered::decode(&*inner)?;
        self.sequence += 1;
        if inner.sequence != Some(self.sequence) {
            return Err("messages out of order".into());
        }
        Ok(Frame::decode(&*inner.message.unwrap_or_default())?)
    }
}

pub struct Link {
    stream: TcpStream,
    key: Key,
    frames: Receiver<Result<Frame, Stop>>,
    texts: HashMap<i64, Vec<u8>>,
    spoke: Instant,
    wish: Wish,
    pub files: HashSet<i64>,
    pub code: String,
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both); // ends the reading thread
    }
}

impl Link {
    fn new(stream: TcpStream, secret: [u8; 32], hello: [&[u8]; 2], server: bool, wish: Wish) -> Result<Self, Stop> {
        let hello = hello.concat();
        let auth = derive(&secret, b"UKEY2 v1 auth", &hello);
        let next = derive(&secret, b"UKEY2 v1 next", &hello);
        let (client, host) = (Key::new(&next, "client"), Key::new(&next, "server"));
        let (key, mut theirs) = if server { (host, client) } else { (client, host) };
        stream.set_read_timeout(Some(Duration::from_secs(60)))?;
        let mut input = stream.try_clone()?;
        // A short queue, so a fast phone waits for the disk instead of filling the memory.
        let (tx, frames) = sync_channel(4);
        std::thread::spawn(move || loop {
            let f = read_frame(&mut input).and_then(|raw| theirs.open(&raw));
            let over = f.is_err();
            if tx.send(f).is_err() || over {
                return;
            }
        });
        Ok(Link {
            stream,
            key,
            frames,
            texts: HashMap::new(),
            spoke: Instant::now(),
            wish,
            files: HashSet::new(),
            code: code(&auth),
        })
    }

    fn ready(s: &TcpStream) -> Result<(), Stop> {
        s.set_nodelay(true)?;
        s.set_read_timeout(Some(Duration::from_secs(15)))?;
        Ok(s.set_write_timeout(Some(Duration::from_secs(30)))?)
    }

    /// The sending side.
    pub fn connect(mut s: TcpStream, endpoint: &str, name: &str, info: Vec<u8>, wish: Wish) -> Result<Self, Stop> {
        Self::ready(&s)?;
        let request = Request {
            endpoint: Some(endpoint.into()),
            name: Some(name.into()),
            mediums: vec![5], // the local network only
            info: Some(info),
        };
        let hello = frame(FrameV1 { kind: Some(1), request: Some(request), ..Default::default() });
        write_frame(&mut s, &hello.encode_to_vec())?;
        let secret = Secret::new();
        let finish = ClientFinish { key: Some(secret.public()) }.encode_to_vec();
        let finish = Ukey { kind: Some(4), data: Some(finish) }.encode_to_vec();
        let commitment = Commitment { cipher: Some(CIPHER), hash: Some(Sha512::digest(&finish).to_vec()) };
        let init = ClientInit {
            version: Some(1),
            random: Some(random::<32>().into()),
            commitments: vec![commitment],
            next_protocol: Some(NEXT.into()),
        };
        let init = Ukey { kind: Some(2), data: Some(init.encode_to_vec()) }.encode_to_vec();
        write_frame(&mut s, &init)?;
        let answer = read_frame(&mut s)?;
        let u = Ukey::decode(&*answer)?;
        let host = ServerInit::decode(&*u.data.unwrap_or_default())?;
        if u.kind != Some(3) || host.version != Some(1) || host.cipher != Some(CIPHER) {
            return Err("no common encryption".into());
        }
        let shared = secret.shared(&host.key.unwrap_or_default())?;
        write_frame(&mut s, &finish)?;
        write_frame(&mut s, &accepted().encode_to_vec())?;
        check_accepted(&read_frame(&mut s)?)?;
        Self::new(s, shared, [&init, &answer], false, wish)
    }

    /// The receiving side. Also returns what the phone says about itself.
    pub fn accept(mut s: TcpStream, wish: Wish) -> Result<(Self, Vec<u8>), Stop> {
        Self::ready(&s)?;
        let hello = Frame::decode(&*read_frame(&mut s)?)?.v1.unwrap_or_default();
        let info = hello.request.and_then(|r| r.info).ok_or("not a Quick Share request")?;
        let init = read_frame(&mut s)?;
        let u = Ukey::decode(&*init)?;
        let client = ClientInit::decode(&*u.data.unwrap_or_default())?;
        let commitment = client.commitments.into_iter().find(|c| c.cipher == Some(CIPHER)).and_then(|c| c.hash);
        let random_ok = client.random.is_some_and(|r| r.len() == 32);
        let (true, true, Some(commitment)) =
            (u.kind == Some(2) && client.version == Some(1), random_ok && client.next_protocol.as_deref() == Some(NEXT), commitment)
        else {
            return Err("no common encryption".into());
        };
        let secret = Secret::new();
        let answer = ServerInit {
            version: Some(1),
            random: Some(random::<32>().into()),
            cipher: Some(CIPHER),
            key: Some(secret.public()),
        };
        let answer = Ukey { kind: Some(3), data: Some(answer.encode_to_vec()) }.encode_to_vec();
        write_frame(&mut s, &answer)?;
        let finish = read_frame(&mut s)?;
        if Sha512::digest(&finish)[..] != commitment[..] {
            return Err("the phone changed its key".into());
        }
        let u = Ukey::decode(&*finish)?;
        let key = ClientFinish::decode(&*u.data.unwrap_or_default())?.key.unwrap_or_default();
        let shared = secret.shared(&key)?;
        check_accepted(&read_frame(&mut s)?)?;
        write_frame(&mut s, &accepted().encode_to_vec())?;
        Ok((Self::new(s, shared, [&init, &answer], true, wish)?, info))
    }

    fn write(&mut self, v1: FrameV1) -> Result<(), Stop> {
        let sealed = self.key.seal(&frame(v1));
        self.spoke = Instant::now();
        write_frame(&mut self.stream, &sealed)
    }

    fn keep_alive(&mut self, ack: bool) -> Result<(), Stop> {
        self.write(FrameV1 { kind: Some(5), keep_alive: Some(KeepAlive { ack: Some(ack) }), ..Default::default() })
    }

    /// `kind` is 1 for bytes and 2 for a file.
    pub fn part(&mut self, id: i64, kind: i32, total: i64, offset: i64, body: Option<Vec<u8>>, last: bool) -> Result<(), Stop> {
        let header = PayloadHeader { id: Some(id), kind: Some(kind), total: Some(total), sensitive: Some(false) };
        let chunk = Chunk { flags: Some(last.into()), offset: Some(offset), body };
        let payload = Payload { kind: Some(1), header: Some(header), chunk: Some(chunk), control: None };
        self.write(FrameV1 { kind: Some(3), payload: Some(payload), ..Default::default() })
    }

    pub fn share(&mut self, v1: ShareV1) -> Result<(), Stop> {
        let bytes = Share { version: Some(1), v1: Some(v1) }.encode_to_vec();
        let (id, total) = (id(), bytes.len() as i64);
        // Android sends the end separately and expects the same.
        self.part(id, 1, total, 0, Some(bytes), false)?;
        self.part(id, 1, total, total, None, true)
    }

    /// The next thing worth acting on, or None after `wait`.
    pub fn next(&mut self, wait: Duration) -> Result<Option<Event>, Stop> {
        let end = Instant::now() + wait;
        loop {
            if self.wish.load(Relaxed) == STOP {
                return Err(Stop::Cancelled);
            }
            if self.spoke.elapsed() > KEEP_ALIVE {
                self.keep_alive(false)?;
            }
            let left = end.saturating_duration_since(Instant::now());
            let f = match self.frames.recv_timeout(left.min(Duration::from_millis(200))) {
                Ok(f) => f?.v1.unwrap_or_default(),
                Err(RecvTimeoutError::Timeout) if left.is_zero() => return Ok(None),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err("connection closed".into()),
            };
            match f.kind {
                Some(3) => {
                    if let Some(e) = self.payload(f.payload.unwrap_or_default())? {
                        return Ok(Some(e));
                    }
                }
                Some(5) if f.keep_alive.and_then(|k| k.ack) != Some(true) => self.keep_alive(true)?,
                Some(6) => return Err("the phone ended the connection".into()),
                _ => {}
            }
        }
    }

    fn payload(&mut self, p: Payload) -> Result<Option<Event>, Stop> {
        if p.control.is_some_and(|c| matches!(c.event, Some(1 | 2))) {
            return Err(Stop::Cancelled);
        }
        let (Some(h), Some(c)) = (p.header, p.chunk) else { return Ok(None) };
        let (id, last) = (h.id.unwrap_or_default(), c.flags.unwrap_or_default() & 1 == 1);
        let (offset, body) = (c.offset.unwrap_or_default(), c.body.unwrap_or_default());
        if self.files.contains(&id) {
            return Ok(Some(Event::Part { id, offset, body, last }));
        }
        if h.kind != Some(1) {
            return Err("a file that was not announced".into());
        }
        let text = self.texts.entry(id).or_default();
        if offset != text.len() as i64 || text.len() + body.len() > MAX_FRAME as usize {
            return Err("messages out of order".into());
        }
        text.extend(body);
        if self.texts.len() > 16 {
            return Err("too many messages at once".into());
        }
        if !last {
            return Ok(None);
        }
        let share = Share::decode(&*self.texts.remove(&id).unwrap_or_default())?.v1.unwrap_or_default();
        if share.kind == Some(6) { Err(Stop::Cancelled) } else { Ok(Some(Event::Share(share))) }
    }

    /// Waits for one kind of sharing message and lets the others pass.
    pub fn expect(&mut self, kind: i32, wait: Duration) -> Result<ShareV1, Stop> {
        let end = Instant::now() + wait;
        loop {
            match self.next(end.saturating_duration_since(Instant::now()))? {
                Some(Event::Share(s)) if s.kind == Some(kind) => return Ok(s),
                Some(_) => {}
                None => return Err("the phone didn't answer".into()),
            }
        }
    }

    /// Google accounts would prove who is who here. Without one, both sides say they cannot tell.
    pub fn pair(&mut self) -> Result<(), Stop> {
        let wait = Duration::from_secs(30);
        let key = PairedKey { signed: Some(random::<72>().into()), secret_hash: Some(random::<6>().into()) };
        self.share(ShareV1 { kind: Some(3), paired_key: Some(key), ..Default::default() })?;
        self.expect(3, wait)?;
        self.share(ShareV1 { kind: Some(4), paired_result: Some(PairedResult { status: Some(3) }), ..Default::default() })?;
        self.expect(4, wait).map(drop)
    }

    /// Says goodbye and waits until the phone has read everything.
    pub fn finish(mut self, wait: Duration) {
        let bye = FrameV1 { kind: Some(6), disconnection: Some(Empty {}), ..Default::default() };
        if self.write(bye).is_ok() && self.stream.shutdown(Shutdown::Write).is_ok() {
            let end = Instant::now() + wait;
            while let Ok(Ok(f)) = self.frames.recv_timeout(end.saturating_duration_since(Instant::now())) {
                if f.v1.is_some_and(|v| v.kind == Some(6)) {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_and_keys_match_known_values() {
        // Worked out by hand from the published algorithm.
        assert_eq!(code(&[1]), "0001");
        assert_eq!(code(&[0, 1]), "0031");
        assert_eq!(code(&[255, 255]), "0032");
        assert_eq!(signed(&[0, 0, 200]), [0, 200]);
        assert_eq!(signed(&[0, 100]), [100]);
        assert_eq!(unsigned(&[0, 200]).unwrap()[31], 200);
        assert!(unsigned(&[1; 33]).is_err());
        let salt = Sha256::digest("D2D");
        assert_eq!(salt[..4], [0x82, 0xAA, 0x55, 0xA0]);
    }

    /// Values computed with OpenSSL, outside this program, so a shared mistake cannot hide.
    #[test]
    fn agrees_with_another_implementation() {
        let hex = |s: &str| -> Vec<u8> { (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect() };
        let key = |b: u8| Secret(Option::from(NonZeroScalar::from_repr([b; 32].into())).unwrap());
        let (a, b) = (hex("080112440a200217e617f0b6443928278f96999e69a23a4f2c152bdf6d6cdf66e5b80282d4ed1220194a7debcb97712d2dda3ca85aa8765a56f45fc758599652f2897c65306e5794"), hex("080112450a2100d65a93977caa3d1b081852ff57a79e465f1660577304baead505dd3a48589cf3122050185e895372df6221ea3a137557e473fddb6755f05bd507c3c533fce9c91285"));
        assert_eq!((key(0x11).public(), key(0x22).public()), (a.clone(), b.clone()));
        let secret = key(0x11).shared(&b).unwrap();
        assert_eq!(secret, key(0x22).shared(&a).unwrap());
        assert_eq!(secret[..], hex("98f5bf15dbc72627acd9a8ab61ce21349ea3496d79136adf08ad381cc9c0fa25"));
        let hello = b"client init|server init";
        assert_eq!(code(&derive(&secret, b"UKEY2 v1 auth", hello)), "2741");
        let sealed = hex("0a300a1c080110022a10070707070707070707070707070707073204080d100112107b25499588da97fbe2243100f8faad50122020726ed1574d623b1b7728cc4b9b3bb8cccf84632ee80bfdab55d52a7c5c076f");
        let f = Key::new(&derive(&secret, b"UKEY2 v1 next", hello), "client").open(&sealed).unwrap().v1.unwrap();
        assert_eq!((f.kind, f.keep_alive.unwrap().ack), (Some(5), Some(true)));
    }

    #[test]
    fn changed_repeated_or_foreign_messages_are_refused() {
        let (mut a, mut b) = (Key::new(b"x", "client"), Key::new(b"x", "client"));
        let f = frame(FrameV1 { kind: Some(5), ..Default::default() });
        let good = a.seal(&f);
        assert_eq!(b.open(&good).unwrap(), f);
        assert!(b.open(&good).is_err(), "repeated");
        let mut b = Key::new(b"x", "client");
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 1;
            assert!(b.open(&bad).map_or(true, |got| got == f), "byte {i}");
        }
        assert!(Key::new(b"x", "server").open(&good).is_err(), "wrong key");
    }
}
