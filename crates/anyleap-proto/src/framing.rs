//! `u32` big-endian length prefix + JSON; same wire format as the desktop link.
// ponytail: duplicated from src-tauri/src/kvm/protocol.rs; dedup when src-tauri adopts anyleap-proto (SPEC-35 Phase 1)
use serde::{de::DeserializeOwned, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const MAX_FRAME: usize = 16 * 1024 * 1024;

pub async fn write_frame<W, T>(w: &mut W, msg: &T) -> std::io::Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let body = serde_json::to_vec(msg).map_err(std::io::Error::other)?;
    if body.len() > MAX_FRAME {
        return Err(std::io::Error::other("frame too large"));
    }
    w.write_all(&(body.len() as u32).to_be_bytes()).await?;
    w.write_all(&body).await
}

/// Returns `Ok(None)` on clean EOF before a frame starts.
pub async fn read_frame<R, T>(r: &mut R) -> std::io::Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    read_frame_capped(r, MAX_FRAME).await
}

/// Like `read_frame` but rejects frames over `max` bytes before allocating.
pub async fn read_frame_capped<R, T>(r: &mut R, max: usize) -> std::io::Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let Some(body) = read_frame_body(r, max).await? else {
        return Ok(None);
    };
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(std::io::Error::other)
}

/// Like `read_frame` but ignores frames that are not a known `T`, so a newer peer
/// stays connected. Skipped frames are not logged: they may carry phone content.
pub async fn read_frame_skip_unknown<R, T>(r: &mut R) -> std::io::Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    loop {
        let Some(body) = read_frame_body(r, MAX_FRAME).await? else {
            return Ok(None);
        };
        if let Ok(v) = serde_json::from_slice(&body) {
            return Ok(Some(v));
        }
    }
}

async fn read_frame_body<R>(r: &mut R, max: usize) -> std::io::Result<Option<Vec<u8>>>
where
    R: AsyncRead + Unpin,
{
    let mut len = [0u8; 4];
    match r.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_be_bytes(len) as usize;
    if len > max {
        return Err(std::io::Error::other("frame too large"));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    Ok(Some(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn round_trip_then_clean_eof() {
        let mut buf = Vec::new();
        write_frame(&mut buf, &"hello").await.unwrap();
        assert_eq!(buf, b"\x00\x00\x00\x07\"hello\"");
        let mut r = buf.as_slice();
        let got: Option<String> = read_frame(&mut r).await.unwrap();
        assert_eq!(got.as_deref(), Some("hello"));
        assert!(read_frame::<_, String>(&mut r).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn frame_over_cap_is_rejected_before_the_body() {
        // Header only: the cap must trigger without waiting for (or allocating) a body.
        let mut r: &[u8] = &100u32.to_be_bytes();
        let err = read_frame_capped::<_, String>(&mut r, 99)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "frame too large");
    }

    #[tokio::test]
    async fn truncated_body_is_an_error() {
        let mut r: &[u8] = b"\x00\x00\x00\x07\"hel";
        let err = read_frame::<_, String>(&mut r).await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof);
    }

    #[tokio::test]
    async fn unknown_kind_is_skipped() {
        use crate::phone::PhoneMsg;
        let welcome = PhoneMsg::Welcome {
            proto: 1,
            pc_id: "id".into(),
            pc_name: "pc".into(),
        };
        let mut buf = Vec::new();
        write_frame(&mut buf, &serde_json::json!({"kind": "future_thing"}))
            .await
            .unwrap();
        write_frame(&mut buf, &welcome).await.unwrap();
        let mut r = buf.as_slice();
        let got = read_frame_skip_unknown::<_, PhoneMsg>(&mut r)
            .await
            .unwrap();
        assert_eq!(got, Some(welcome));
        let end = read_frame_skip_unknown::<_, PhoneMsg>(&mut r)
            .await
            .unwrap();
        assert_eq!(end, None);
    }
}
