//! The parts of Google's Quick Share messages that RustDrop uses. Field numbers follow Chromium's .proto files.
use prost::Message;

/// Every field is optional on the wire, so every one is checked where it is used.
macro_rules! message {
    ($($(#[$doc:meta])* $name:ident { $($(#[$field:meta])* $f:ident: $t:ty,)* })*) => {
        $($(#[$doc])* #[derive(Clone, PartialEq, Message)] pub struct $name { $($(#[$field])* pub $f: $t,)* })*
    };
}

message! {
    /// UKEY2, the key exchange.
    Ukey {
        #[prost(int32, optional, tag = "1")] kind: Option<i32>,
        #[prost(bytes = "vec", optional, tag = "2")] data: Option<Vec<u8>>,
    }
    ClientInit {
        #[prost(int32, optional, tag = "1")] version: Option<i32>,
        #[prost(bytes = "vec", optional, tag = "2")] random: Option<Vec<u8>>,
        #[prost(message, repeated, tag = "3")] commitments: Vec<Commitment>,
        #[prost(string, optional, tag = "4")] next_protocol: Option<String>,
    }
    Commitment {
        #[prost(int32, optional, tag = "1")] cipher: Option<i32>,
        #[prost(bytes = "vec", optional, tag = "2")] hash: Option<Vec<u8>>,
    }
    ServerInit {
        #[prost(int32, optional, tag = "1")] version: Option<i32>,
        #[prost(bytes = "vec", optional, tag = "2")] random: Option<Vec<u8>>,
        #[prost(int32, optional, tag = "3")] cipher: Option<i32>,
        #[prost(bytes = "vec", optional, tag = "4")] key: Option<Vec<u8>>,
    }
    ClientFinish {
        #[prost(bytes = "vec", optional, tag = "1")] key: Option<Vec<u8>>,
    }
    PublicKey {
        #[prost(int32, optional, tag = "1")] kind: Option<i32>,
        #[prost(message, optional, tag = "2")] p256: Option<Point>,
    }
    Point {
        #[prost(bytes = "vec", optional, tag = "1")] x: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "2")] y: Option<Vec<u8>>,
    }

    /// The encrypted envelope.
    Sealed {
        #[prost(bytes = "vec", optional, tag = "1")] content: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "2")] signature: Option<Vec<u8>>,
    }
    Content {
        #[prost(message, optional, tag = "1")] header: Option<Header>,
        #[prost(bytes = "vec", optional, tag = "2")] body: Option<Vec<u8>>,
    }
    Header {
        #[prost(int32, optional, tag = "1")] signature: Option<i32>,
        #[prost(int32, optional, tag = "2")] encryption: Option<i32>,
        #[prost(bytes = "vec", optional, tag = "5")] iv: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "6")] metadata: Option<Vec<u8>>,
    }
    Metadata {
        #[prost(int32, optional, tag = "1")] kind: Option<i32>,
        #[prost(int32, optional, tag = "2")] version: Option<i32>,
    }
    Numbered {
        #[prost(bytes = "vec", optional, tag = "1")] message: Option<Vec<u8>>,
        #[prost(int32, optional, tag = "2")] sequence: Option<i32>,
    }

    /// The connection layer.
    Frame {
        #[prost(int32, optional, tag = "1")] version: Option<i32>,
        #[prost(message, optional, tag = "2")] v1: Option<FrameV1>,
    }
    FrameV1 {
        #[prost(int32, optional, tag = "1")] kind: Option<i32>,
        #[prost(message, optional, tag = "2")] request: Option<Request>,
        #[prost(message, optional, tag = "3")] response: Option<Response>,
        #[prost(message, optional, tag = "4")] payload: Option<Payload>,
        #[prost(message, optional, tag = "6")] keep_alive: Option<KeepAlive>,
        #[prost(message, optional, tag = "7")] disconnection: Option<Empty>,
    }
    Request {
        #[prost(string, optional, tag = "1")] endpoint: Option<String>,
        #[prost(string, optional, tag = "2")] name: Option<String>,
        #[prost(int32, repeated, packed = "false", tag = "5")] mediums: Vec<i32>,
        #[prost(bytes = "vec", optional, tag = "6")] info: Option<Vec<u8>>,
    }
    Response {
        #[prost(int32, optional, tag = "1")] status: Option<i32>,
        #[prost(int32, optional, tag = "3")] response: Option<i32>,
        #[prost(message, optional, tag = "4")] os: Option<Os>,
    }
    Os {
        #[prost(int32, optional, tag = "1")] kind: Option<i32>,
    }
    KeepAlive {
        #[prost(bool, optional, tag = "1")] ack: Option<bool>,
    }
    Empty {}
    Payload {
        #[prost(int32, optional, tag = "1")] kind: Option<i32>,
        #[prost(message, optional, tag = "2")] header: Option<PayloadHeader>,
        #[prost(message, optional, tag = "3")] chunk: Option<Chunk>,
        #[prost(message, optional, tag = "4")] control: Option<Control>,
    }
    PayloadHeader {
        #[prost(int64, optional, tag = "1")] id: Option<i64>,
        #[prost(int32, optional, tag = "2")] kind: Option<i32>,
        #[prost(int64, optional, tag = "3")] total: Option<i64>,
        #[prost(bool, optional, tag = "4")] sensitive: Option<bool>,
    }
    Chunk {
        #[prost(int32, optional, tag = "1")] flags: Option<i32>,
        #[prost(int64, optional, tag = "2")] offset: Option<i64>,
        #[prost(bytes = "vec", optional, tag = "3")] body: Option<Vec<u8>>,
    }
    Control {
        #[prost(int32, optional, tag = "1")] event: Option<i32>,
    }

    /// The sharing layer.
    Share {
        #[prost(int32, optional, tag = "1")] version: Option<i32>,
        #[prost(message, optional, tag = "2")] v1: Option<ShareV1>,
    }
    ShareV1 {
        #[prost(int32, optional, tag = "1")] kind: Option<i32>,
        #[prost(message, optional, tag = "2")] introduction: Option<Introduction>,
        #[prost(message, optional, tag = "3")] response: Option<Consent>,
        #[prost(message, optional, tag = "4")] paired_key: Option<PairedKey>,
        #[prost(message, optional, tag = "5")] paired_result: Option<PairedResult>,
    }
    Introduction {
        #[prost(message, repeated, tag = "1")] files: Vec<FileInfo>,
        #[prost(message, repeated, tag = "2")] texts: Vec<TextInfo>,
        #[prost(message, repeated, tag = "5")] apps: Vec<AppInfo>,
    }
    FileInfo {
        #[prost(string, optional, tag = "1")] name: Option<String>,
        #[prost(int32, optional, tag = "2")] kind: Option<i32>,
        #[prost(int64, optional, tag = "3")] payload: Option<i64>,
        #[prost(int64, optional, tag = "4")] size: Option<i64>,
        #[prost(string, optional, tag = "5")] mime: Option<String>,
        #[prost(int64, optional, tag = "6")] id: Option<i64>,
    }
    TextInfo {
        #[prost(int64, optional, tag = "4")] payload: Option<i64>,
        #[prost(int64, optional, tag = "5")] size: Option<i64>,
    }
    AppInfo {
        #[prost(int64, repeated, tag = "3")] payloads: Vec<i64>,
        #[prost(string, repeated, tag = "5")] names: Vec<String>,
        #[prost(int64, repeated, tag = "6")] sizes: Vec<i64>,
    }
    Consent {
        #[prost(int32, optional, tag = "1")] status: Option<i32>,
    }
    PairedKey {
        #[prost(bytes = "vec", optional, tag = "1")] signed: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "2")] secret_hash: Option<Vec<u8>>,
    }
    PairedResult {
        #[prost(int32, optional, tag = "1")] status: Option<i32>,
    }
}
