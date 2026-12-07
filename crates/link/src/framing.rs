use crate::LinkError;

pub const MAX_RELAY_PAYLOAD: usize = 1_048_576;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameType {
    Open = 1,
    Data = 2,
    Close = 3,
    /// Relay → computer: one sealed hook delivery, `conn_id` its queue id (PROTOCOL.md §12.4).
    Hook = 4,
    /// Computer → relay: the delivery `conn_id` was dealt with.
    HookAck = 5,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub kind: FrameType,
    pub conn_id: u32,
    pub payload: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloseFrame {
    pub code: u16,
    pub reason: String,
}

impl Frame {
    pub fn encode(&self) -> Result<Vec<u8>, LinkError> {
        if self.conn_id == 0 || self.payload.len() > MAX_RELAY_PAYLOAD {
            return Err(LinkError::Protocol);
        }
        if self.kind == FrameType::Close {
            CloseFrame::decode(&self.payload)?;
        }
        let mut b = Vec::with_capacity(5 + self.payload.len());
        b.push(self.kind as u8);
        b.extend_from_slice(&self.conn_id.to_be_bytes());
        b.extend_from_slice(&self.payload);
        Ok(b)
    }
    pub fn decode(b: &[u8]) -> Result<Self, LinkError> {
        if b.len() < 5 || b.len() > 5 + MAX_RELAY_PAYLOAD {
            return Err(LinkError::Protocol);
        }
        let kind = match b[0] {
            1 => FrameType::Open,
            2 => FrameType::Data,
            3 => FrameType::Close,
            4 => FrameType::Hook,
            5 => FrameType::HookAck,
            _ => return Err(LinkError::Protocol),
        };
        let conn_id = u32::from_be_bytes(b[1..5].try_into().map_err(|_| LinkError::Protocol)?);
        if conn_id == 0 {
            return Err(LinkError::Protocol);
        }
        if kind == FrameType::Close {
            CloseFrame::decode(&b[5..])?;
        }
        Ok(Self {
            kind,
            conn_id,
            payload: b[5..].to_vec(),
        })
    }
}
impl CloseFrame {
    pub fn encode(&self) -> Result<Vec<u8>, LinkError> {
        if self.reason.len() > 123 {
            return Err(LinkError::Protocol);
        }
        let mut v = Vec::with_capacity(2 + self.reason.len());
        v.extend_from_slice(&self.code.to_be_bytes());
        v.extend_from_slice(self.reason.as_bytes());
        Ok(v)
    }
    pub fn decode(b: &[u8]) -> Result<Self, LinkError> {
        if b.is_empty() {
            return Ok(Self {
                code: 1000,
                reason: String::new(),
            });
        }
        if b.len() < 2 || b.len() > 125 {
            return Err(LinkError::Protocol);
        }
        let reason = String::from_utf8(b[2..].to_vec()).map_err(|_| LinkError::Protocol)?;
        Ok(Self {
            code: u16::from_be_bytes([b[0], b[1]]),
            reason,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codec_roundtrip_and_rejects_bounds() {
        let f = Frame {
            kind: FrameType::Data,
            conn_id: 7,
            payload: vec![1, 2, 3],
        };
        assert_eq!(Frame::decode(&f.encode().unwrap()).unwrap(), f);
        assert!(Frame::decode(&[0, 0, 0, 0]).is_err());
        assert!(Frame::decode(&[2, 0, 0, 0, 0]).is_err());
        assert!(
            Frame {
                kind: FrameType::Open,
                conn_id: 0,
                payload: vec![]
            }
            .encode()
            .is_err()
        );
    }

    #[test]
    fn codec_handles_unknown_types_high_conn_id_and_payload_cap() {
        for bad_type in [0u8, 6u8, 0xffu8] {
            assert!(Frame::decode(&[bad_type, 0, 0, 0, 1]).is_err());
        }

        let max_conn = Frame {
            kind: FrameType::Data,
            conn_id: u32::MAX,
            payload: vec![0xaa, 0xbb],
        };
        assert_eq!(
            Frame::decode(&max_conn.encode().unwrap()).unwrap(),
            max_conn
        );

        let max_payload = Frame {
            kind: FrameType::Data,
            conn_id: 1,
            payload: vec![0x55; MAX_RELAY_PAYLOAD],
        };
        let encoded = max_payload.encode().unwrap();
        assert_eq!(encoded.len(), 5 + MAX_RELAY_PAYLOAD);
        assert_eq!(Frame::decode(&encoded).unwrap(), max_payload);

        let oversized = Frame {
            kind: FrameType::Data,
            conn_id: 1,
            payload: vec![0x55; MAX_RELAY_PAYLOAD + 1],
        };
        assert!(oversized.encode().is_err());
        let mut raw_oversized = vec![FrameType::Data as u8, 0, 0, 0, 1];
        raw_oversized.extend(std::iter::repeat_n(0x55, MAX_RELAY_PAYLOAD + 1));
        assert!(Frame::decode(&raw_oversized).is_err());
    }

    #[test]
    fn close_defaults_and_roundtrips() {
        assert_eq!(CloseFrame::decode(&[]).unwrap().code, 1000);
        let c = CloseFrame {
            code: 4400,
            reason: "decryption_failed".into(),
        };
        assert_eq!(CloseFrame::decode(&c.encode().unwrap()).unwrap(), c);
        assert!(CloseFrame::decode(&[0]).is_err());
        assert!(CloseFrame::decode(&[0, 1, 0xff]).is_err());
        assert!(CloseFrame::decode(&[0; 126]).is_err());
        assert!(
            CloseFrame {
                code: 1000,
                reason: "a".repeat(124),
            }
            .encode()
            .is_err()
        );
        assert!(
            Frame {
                kind: FrameType::Close,
                conn_id: 1,
                payload: vec![0],
            }
            .encode()
            .is_err()
        );
    }
}
