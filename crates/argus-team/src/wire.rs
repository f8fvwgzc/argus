//! What travels on a stream of the link.
//!
//! Every stream starts with one byte that says what it is ([`KIND_FRAMES`], [`KIND_STREAM`]
//! or [`KIND_GUEST`]). A frame is a 4-byte length (big-endian) and that many bytes of JSON.
//! The length is checked against a limit before a single byte of the body is read.

use std::{fmt, io};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

/// The longest frame between members: 256 KiB of JSON.
pub const MAX_FRAME: usize = 256 * 1024;
/// The longest frame a guest (a certificate that is no member) may send.
pub const MAX_GUEST_FRAME: usize = 512;
/// The longest first frame of a member connection.
pub const MAX_HELLO: usize = 1024;
/// The longest answer to a guest. It carries what the admin's side hands a joiner.
pub const MAX_ANSWER: usize = 64 * 1024;

/// A member's one stream of frames (one direction; each side opens its own).
pub const KIND_FRAMES: u8 = 1;
/// A two-way byte stream: a header frame, then whatever the layer above writes.
pub const KIND_STREAM: u8 = 2;
/// A guest's one question and its one answer.
pub const KIND_GUEST: u8 = 3;

/// The version of this protocol. A hello with another number is not answered.
pub const VERSION: u32 = 1;

#[derive(Debug)]
pub enum WireError {
    /// The length in front of a frame is over the limit. Nothing of the body was read.
    TooLarge {
        size: usize,
        limit: usize,
    },
    /// The stream ended inside a frame.
    Cut,
    /// The bytes are not JSON of the expected shape.
    NotJson,
    Io(io::Error),
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WireError::TooLarge { size, limit } => {
                write!(f, "a frame of {size} bytes is over the limit of {limit} bytes")
            }
            WireError::Cut => f.write_str("the stream ended inside a frame"),
            WireError::NotJson => f.write_str("a frame is not JSON of the expected shape"),
            WireError::Io(error) => write!(f, "the stream failed: {error}"),
        }
    }
}

impl std::error::Error for WireError {}

/// The first frame each side sends on its frames stream. A member counts as connected only
/// after this arrived.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// [`VERSION`].
    pub v: u32,
    /// The UDP port the sender's link listens on, so the receiver can dial it later.
    pub port: u16,
}

/// The one frame a guest sends.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum GuestAsk {
    /// The first visit: the invite id from the link and the code the person typed.
    Join {
        invite: String,
        code: String,
        name: String,
        /// The UDP port the joiner's link listens on.
        #[serde(default)]
        port: u16,
    },
    /// A later visit: has the admin decided?
    Ask { invite: String },
}

impl fmt::Debug for GuestAsk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The invite id, the code and the name are never printed.
        f.write_str(match self {
            GuestAsk::Join { .. } => "Join",
            GuestAsk::Ask { .. } => "Ask",
        })
    }
}

/// The one frame a guest gets back. No frame at all means: nothing here for you.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum GuestAnswer {
    /// The code was right. The admin has not decided yet: come back.
    Waiting,
    /// The admin admitted this computer. `data` is what the layer above hands the joiner.
    Joined {
        data: serde_json::Value,
    },
    Refused,
    /// The invite id was right and the code was not. `left` more tries before the invite
    /// is void.
    WrongCode {
        left: u32,
    },
}

impl fmt::Debug for GuestAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // What the host hands a joiner is not printed.
        match self {
            GuestAnswer::Waiting => f.write_str("Waiting"),
            GuestAnswer::Joined { .. } => f.write_str("Joined"),
            GuestAnswer::Refused => f.write_str("Refused"),
            GuestAnswer::WrongCode { left } => write!(f, "WrongCode({left} left)"),
        }
    }
}

/// A value as one frame: the length and the JSON. An error when it is over `limit`.
pub fn encode_within<T: Serialize>(value: &T, limit: usize) -> Result<Vec<u8>, WireError> {
    let body = serde_json::to_vec(value).map_err(|_| WireError::NotJson)?;
    if body.len() > limit {
        return Err(WireError::TooLarge {
            size: body.len(),
            limit,
        });
    }
    let mut frame = Vec::with_capacity(body.len() + 4);
    frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

/// A value as one frame of at most [`MAX_FRAME`].
pub fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, WireError> {
    encode_within(value, MAX_FRAME)
}

/// The length a 4-byte head announces, checked against `limit`.
pub fn body_len(head: [u8; 4], limit: usize) -> Result<usize, WireError> {
    let size = u32::from_be_bytes(head) as usize;
    if size > limit {
        return Err(WireError::TooLarge { size, limit });
    }
    Ok(size)
}

/// Reads one frame's body. `None` when the stream ended cleanly before a frame.
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R, limit: usize) -> Result<Option<Vec<u8>>, WireError> {
    let mut head = [0u8; 4];
    let mut have = 0;
    while have < head.len() {
        match reader.read(&mut head[have..]).await {
            Ok(0) if have == 0 => return Ok(None),
            Ok(0) => return Err(WireError::Cut),
            Ok(n) => have += n,
            Err(error) => return Err(WireError::Io(error)),
        }
    }
    let size = body_len(head, limit)?;
    let mut body = vec![0u8; size];
    match reader.read_exact(&mut body).await {
        Ok(_) => Ok(Some(body)),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Err(WireError::Cut),
        Err(error) => Err(WireError::Io(error)),
    }
}

/// Reads one frame and takes it as `T`.
pub async fn read_as<R: AsyncRead + Unpin, T: for<'de> Deserialize<'de>>(
    reader: &mut R,
    limit: usize,
) -> Result<Option<T>, WireError> {
    match read_frame(reader, limit).await? {
        Some(body) => serde_json::from_slice(&body).map(Some).map_err(|_| WireError::NotJson),
        None => Ok(None),
    }
}

/// Writes bytes that [`encode`] made.
pub async fn write_all<W: AsyncWrite + Unpin>(writer: &mut W, bytes: &[u8]) -> Result<(), WireError> {
    writer.write_all(bytes).await.map_err(WireError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn frames_go_through_in_order_and_the_end_is_clean() {
        run(async {
            let (mut a, mut b) = tokio::io::duplex(64 * 1024);
            write_all(&mut a, &encode(&json!({"n": 1})).unwrap()).await.unwrap();
            write_all(&mut a, &encode(&json!({"text": "сайн уу"})).unwrap())
                .await
                .unwrap();
            drop(a);
            let first: serde_json::Value = read_as(&mut b, MAX_FRAME).await.unwrap().unwrap();
            assert_eq!(first, json!({"n": 1}));
            let second: serde_json::Value = read_as(&mut b, MAX_FRAME).await.unwrap().unwrap();
            assert_eq!(second, json!({"text": "сайн уу"}));
            assert!(read_frame(&mut b, MAX_FRAME).await.unwrap().is_none());
        });
    }

    #[test]
    fn a_frame_over_the_limit_is_not_made_and_not_read() {
        let big = json!({"text": "x".repeat(MAX_FRAME)});
        assert!(matches!(encode(&big), Err(WireError::TooLarge { .. })));
        let fits = json!("x".repeat(MAX_FRAME - 2));
        assert_eq!(encode(&fits).unwrap().len(), MAX_FRAME + 4);

        run(async {
            // Only a head that announces 300 KiB: the reader refuses before any body.
            let (mut a, mut b) = tokio::io::duplex(1024);
            a.write_all(&(300u32 * 1024).to_be_bytes()).await.unwrap();
            let refused = read_frame(&mut b, MAX_FRAME).await;
            assert!(matches!(
                refused,
                Err(WireError::TooLarge { size, limit }) if size == 300 * 1024 && limit == MAX_FRAME
            ));

            // A guest's limit is 512 bytes.
            let (mut a, mut b) = tokio::io::duplex(4096);
            a.write_all(&513u32.to_be_bytes()).await.unwrap();
            assert!(matches!(
                read_frame(&mut b, MAX_GUEST_FRAME).await,
                Err(WireError::TooLarge { .. })
            ));
        });
    }

    #[test]
    fn a_stream_that_ends_inside_a_frame_is_an_error() {
        run(async {
            let (mut a, mut b) = tokio::io::duplex(1024);
            a.write_all(&[0, 0]).await.unwrap();
            drop(a);
            assert!(matches!(read_frame(&mut b, MAX_FRAME).await, Err(WireError::Cut)));

            let (mut a, mut b) = tokio::io::duplex(1024);
            a.write_all(&10u32.to_be_bytes()).await.unwrap();
            a.write_all(b"{\"a\"").await.unwrap();
            drop(a);
            assert!(matches!(read_frame(&mut b, MAX_FRAME).await, Err(WireError::Cut)));

            let (mut a, mut b) = tokio::io::duplex(1024);
            a.write_all(&3u32.to_be_bytes()).await.unwrap();
            a.write_all(b"{{{").await.unwrap();
            let bad: Result<Option<serde_json::Value>, _> = read_as(&mut b, MAX_FRAME).await;
            assert!(matches!(bad, Err(WireError::NotJson)));
        });
    }

    #[test]
    fn a_guests_question_fits_its_limit() {
        let ask = GuestAsk::Join {
            invite: "0".repeat(32),
            code: "ABC123".to_string(),
            name: "б".repeat(crate::pair::NAME_CHARS),
            port: 65535,
        };
        let frame = encode_within(&ask, MAX_GUEST_FRAME).unwrap();
        assert!(frame.len() <= MAX_GUEST_FRAME + 4);
        let back: GuestAsk = serde_json::from_slice(&frame[4..]).unwrap();
        assert_eq!(back, ask);
        assert_eq!(
            serde_json::to_value(GuestAnswer::WrongCode { left: 4 }).unwrap(),
            json!({"t": "wrong_code", "left": 4})
        );
        assert_eq!(
            serde_json::to_value(GuestAnswer::Waiting).unwrap(),
            json!({"t": "waiting"})
        );
    }
}
