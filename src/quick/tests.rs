use super::*;
use std::sync::mpsc::{channel, Receiver};

struct Room(PathBuf);
impl Room {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rustdrop-quick-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("out")).unwrap();
        Room(dir)
    }
    fn file(&self, name: &str, data: &[u8]) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, data).unwrap();
        p
    }
    fn stored(&self) -> Vec<String> {
        let mut all: Vec<_> = std::fs::read_dir(self.0.join("out"))
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    }
}
impl Drop for Room {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Starts a receiver on this PC only, and answers its question.
fn receiver(room: &Room, answer: u8) -> (TcpStream, Receiver<Value>, Wish) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (stream, _) = listener.accept().unwrap();
    let (tx, rx) = channel();
    let wish = Wish::default();
    let (dir, w) = (room.0.join("out"), wish.clone());
    let emit: Emit = Arc::new(move |v: Value| {
        if v["event"] == "asked" {
            w.store(answer, Relaxed);
        }
        let _ = tx.send(v);
    });
    let w = wish.clone();
    thread::spawn(move || receive(stream, &dir, "q:in", &w, &emit));
    (client, rx, wish)
}

#[test]
fn files_arrive_whole_and_replace_nothing() {
    let room = Room::new("whole");
    let big: Vec<u8> = (0..3_000_001u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(room.0.join("out/poza ș.jpg"), b"mine").unwrap();
    let files = [room.file("poza ș.jpg", &big), room.file("empty.txt", b"")];
    let (client, rx, _) = receiver(&room, ACCEPT);
    let codes = Mutex::new(vec![]);
    let tell = |v: Value| codes.lock().unwrap().extend(v["code"].as_str().map(str::to_owned));
    assert_eq!(send(client, "ABCD", "RustDrop", &files, &Wish::default(), &tell), Ok(()));
    let events: Vec<Value> = rx.iter().collect();
    assert_eq!(events[0]["sender"], "RustDrop");
    assert_eq!(events[0]["total"], big.len());
    assert_eq!(events[0]["code"], *codes.lock().unwrap()[0], "both screens show the same code");
    assert_eq!(events.last().unwrap()["event"], "stored");
    assert_eq!(room.stored(), ["empty.txt", "poza ș (1).jpg", "poza ș.jpg"]);
    assert_eq!(std::fs::read(room.0.join("out/poza ș (1).jpg")).unwrap(), big);
    assert_eq!(std::fs::read(room.0.join("out/poza ș.jpg")).unwrap(), b"mine");
}

#[test]
fn declining_stores_nothing() {
    let room = Room::new("no");
    let (client, rx, _) = receiver(&room, STOP);
    let file = room.file("a.txt", b"hello");
    assert_eq!(send(client, "ABCD", "x", &[file], &Wish::default(), &|_| {}), Err(Stop::Declined));
    assert!(rx.iter().all(|e| e["event"] != "stored"));
    assert!(room.stored().is_empty());
}

#[test]
fn cancelling_halfway_leaves_no_half_file() {
    let room = Room::new("half");
    let (client, rx, _) = receiver(&room, ACCEPT);
    let file = room.file("a.bin", &vec![1; 40_000_000]);
    let wish = Wish::default();
    let w = wish.clone();
    let tell = move |v: Value| {
        if v["state"] == "sending" {
            w.store(STOP, Relaxed);
        }
    };
    assert_eq!(send(client, "ABCD", "x", &[file], &wish, &tell), Err(Stop::Cancelled));
    assert_eq!(rx.iter().last().unwrap()["event"], "lost");
    assert!(room.stored().is_empty());
}

#[test]
fn closing_rustdrop_leaves_no_half_file() {
    let room = Room::new("quit");
    let (client, rx, wish) = receiver(&room, ACCEPT);
    let file = room.file("a.bin", &vec![1; 40_000_000]);
    let sender = thread::spawn(move || send(client, "ABCD", "x", &[file], &Wish::default(), &|_| {}));
    while rx.recv().unwrap()["event"] != "incoming" {}
    wish.store(STOP, Relaxed);
    assert_eq!(rx.iter().last().unwrap()["event"], "lost");
    assert!(sender.join().unwrap().is_err());
    assert!(room.stored().is_empty());
}

#[test]
fn hostile_names_stay_in_the_folder() {
    for (from, to) in [
        (r"..\..\Startup\x.exe", "x.exe"),
        ("../../x.txt", "x.txt"),
        ("a.txt:Zone.Identifier", "a.txt_Zone.Identifier"),
        ("CON.txt", "_CON.txt"),
        ("com1", "_com1"),
        ("computer.txt", "computer.txt"),
        ("x.jpg. . ", "x.jpg"),
        ("..", "_"),
        ("", "_"),
        ("a\u{0}b\n.png", "a_b_.png"),
    ] {
        assert_eq!(safe(from), to, "{from:?}");
    }
    let long = safe(&format!("{}.jpeg", "ș".repeat(400)));
    assert!(long.ends_with(".jpeg") && long.chars().count() == 150);
}

#[test]
fn bad_lists_are_refused() {
    let list = |size| Introduction {
        files: vec![FileInfo { payload: Some(1), size, ..Default::default() }],
        ..Default::default()
    };
    assert!(announced(list(Some(-1))).is_err());
    assert!(announced(list(None)).is_err());
    assert_eq!(announced(list(Some(5))).unwrap()[&1].size, 5);
}

#[test]
fn garbage_ends_quietly() {
    let room = Room::new("garbage");
    for junk in [&b"GET / HTTP/1.1\r\n\r\n"[..], &[0, 0, 0, 3, 1, 2, 3], &[0xFF; 64], &[]] {
        let (mut client, rx, _) = receiver(&room, ACCEPT);
        client.write_all(junk).unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        assert_eq!(rx.iter().count(), 0);
    }
    assert!(room.stored().is_empty());
}

#[test]
fn names_come_from_visible_devices_only() {
    assert_eq!(name(&info("Galaxy S24")).unwrap(), "Galaxy S24");
    let mut hidden = info("x");
    hidden[0] |= 0x10;
    assert_eq!(name(&hidden), None);
    assert_eq!(name(&[0; 5]), None);
    assert_eq!(name(&[&[0; 17][..], &[9, b'a']].concat()), None);
}

/// Uses the real network and Bluetooth, but never touches the Wi-Fi connection.
#[test]
#[ignore]
fn this_pc_can_be_found_and_can_call_phones() {
    let (tx, rx) = channel();
    let emit: Emit = Arc::new(move |v: Value| drop(tx.send(v)));
    nearby::start("I0FCQ0T8n14AAA", &URL_SAFE_NO_PAD.encode(info("RustDrop test")), 50999, emit).unwrap();
    nearby::beacon(true);
    thread::sleep(Duration::from_secs(4));
    println!("bluetooth: {:?}", nearby::state());
    println!("nearby: {:?}", rx.try_iter().collect::<Vec<_>>());
    assert_eq!(nearby::state(), Some(2), "Bluetooth signal is not on the air");
    nearby::stop();
}
