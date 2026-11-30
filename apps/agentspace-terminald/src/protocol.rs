//! 终端帧协议 —— daemon 与客户端之间的线上格式。
//!
//! # 为什么自己定一套
//!
//! 终端输出是**高频**数据（`cat bigfile` 能到几 MB/s）。Tauri 事件走 JSON 序列化 +
//! IPC，高频下开销大，而且没有流控。WebSocket 有二进制帧、有背压、浏览器原生支持。
//!
//! 格式借鉴 Orca 的 `terminal-stream-protocol`（它有 17 个 opcode），
//! 但**只做我们要的** —— 不照抄它的复杂度。
//!
//! # 帧结构（16 字节头 + 载荷）
//!
//! ```text
//!  0                   1                   2                   3
//!  0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
//! +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
//! |     magic      |      ver       |            opcode            |
//! +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
//! |                            length                             |
//! +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
//! |                           streamId                            |
//! +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
//! |                              seq                              |
//! +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
//! ```
//!
//! - `magic` —— 固定 `0x74`（ASCII `'t'`）。用来快速排除垃圾数据
//! - `ver` —— 协议版本，当前 `1`
//! - `opcode` —— 见 [`Opcode`]
//! - `length` —— 载荷字节数（不含头）
//! - `streamId` —— 终端流 id（同一 daemon 内唯一）
//! - `seq` —— 该流内单调递增的序号。**从 1 开始**
//!
//! 所有整数都是**大端**（网络字节序）。
//!
//! # 为什么 seq 从 1 开始
//!
//! `0` 留给「还没有数据」的情况 —— 客户端拿 `seq` 判断「我是不是漏了帧」时，
//! `0` 是明显的哨兵值，不用跟真实序号混在一起。

use serde::{Deserialize, Serialize};

/// 帧头长度。
pub const HEADER_LEN: usize = 16;

/// magic 字节 —— ASCII `'t'`。
pub const MAGIC: u8 = 0x74;

/// 当前协议版本。
pub const VERSION: u8 = 1;

/// 单帧载荷上限（16 MB）。
///
/// 太大了没意义 —— 输出会分批发；太小了 `cat` 大文件时容易撞上。
pub const MAX_PAYLOAD: usize = 16 * 1024 * 1024;

/// 帧的操作码。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u16)]
pub enum Opcode {
    /// 终端输出（daemon → client）。
    Output = 1,
    /// 快照开始，重连时补历史（daemon → client）。
    SnapshotStart = 2,
    /// 快照内容（daemon → client）。
    SnapshotChunk = 3,
    /// 快照结束（daemon → client）。
    SnapshotEnd = 4,
    /// 输入注入（client → daemon）。
    Input = 5,
    /// 尺寸变化（client → daemon）。
    Resize = 6,
    /// 流控回执（client → daemon）。
    Ack = 7,
    /// 错误（daemon → client）。
    Error = 8,
}

impl Opcode {
    /// 从 u16 解出操作码。
    pub fn from_u16(value: u16) -> Option<Self> {
        match value {
            1 => Some(Self::Output),
            2 => Some(Self::SnapshotStart),
            3 => Some(Self::SnapshotChunk),
            4 => Some(Self::SnapshotEnd),
            5 => Some(Self::Input),
            6 => Some(Self::Resize),
            7 => Some(Self::Ack),
            8 => Some(Self::Error),
            _ => None,
        }
    }
}

/// 帧载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Payload {
    /// 输出字节。
    Output(Vec<u8>),
    /// 快照开始。载荷是快照总字节数。
    SnapshotStart(u64),
    /// 快照内容。
    SnapshotChunk(Vec<u8>),
    /// 快照结束。
    SnapshotEnd,
    /// 输入字节。
    Input(Vec<u8>),
    /// 终端尺寸（列，行）。
    Resize { cols: u16, rows: u16 },
    /// 流控回执 —— 客户端已消费到哪个序号。
    Ack { seq: u32 },
    /// 错误信息（UTF-8）。
    Error(String),
}

/// 一个完整的帧。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// 操作码。
    pub opcode: Opcode,
    /// 所属的终端流 id。
    pub stream_id: u32,
    /// 流内单调递增序号，从 1 开始。
    pub seq: u32,
    /// 载荷。
    pub payload: Payload,
}

impl Frame {
    /// 编码成字节。
    pub fn encode(&self) -> Vec<u8> {
        let body = self.encode_payload();
        let mut out = Vec::with_capacity(HEADER_LEN + body.len());
        out.push(MAGIC);
        out.push(VERSION);
        out.extend_from_slice(&(self.opcode as u16).to_be_bytes());
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&self.stream_id.to_be_bytes());
        out.extend_from_slice(&self.seq.to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// 编码载荷部分。
    fn encode_payload(&self) -> Vec<u8> {
        match &self.payload {
            Payload::Output(bytes) | Payload::SnapshotChunk(bytes) | Payload::Input(bytes) => {
                bytes.clone()
            }
            Payload::SnapshotStart(total) => total.to_be_bytes().to_vec(),
            Payload::SnapshotEnd => Vec::new(),
            Payload::Resize { cols, rows } => {
                let mut out = Vec::with_capacity(4);
                out.extend_from_slice(&cols.to_be_bytes());
                out.extend_from_slice(&rows.to_be_bytes());
                out
            }
            Payload::Ack { seq } => seq.to_be_bytes().to_vec(),
            Payload::Error(message) => message.as_bytes().to_vec(),
        }
    }

    /// 从字节解出帧。
    ///
    /// 数据不足返回 `Ok(None)`（等更多字节）；格式不对返回 `Err`。
    pub fn decode(bytes: &[u8]) -> Result<Option<(Frame, usize)>, String> {
        if bytes.len() < HEADER_LEN {
            return Ok(None);
        }
        if bytes[0] != MAGIC {
            return Err(format!("magic 不对：{:#x}", bytes[0]));
        }
        if bytes[1] != VERSION {
            return Err(format!("协议版本不对：{}", bytes[1]));
        }
        let opcode_raw = u16::from_be_bytes([bytes[2], bytes[3]]);
        let Some(opcode) = Opcode::from_u16(opcode_raw) else {
            return Err(format!("未知 opcode：{opcode_raw}"));
        };
        let length = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
        if length > MAX_PAYLOAD {
            return Err(format!("载荷太大：{length}"));
        }
        let stream_id = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let seq = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        if bytes.len() < HEADER_LEN + length {
            return Ok(None);
        }
        let body = &bytes[HEADER_LEN..HEADER_LEN + length];
        let payload = match opcode {
            Opcode::Output => Payload::Output(body.to_vec()),
            Opcode::SnapshotStart => {
                if body.len() != 8 {
                    return Err("SnapshotStart 载荷长度不对".to_string());
                }
                let mut buf = [0u8; 8];
                buf.copy_from_slice(body);
                Payload::SnapshotStart(u64::from_be_bytes(buf))
            }
            Opcode::SnapshotChunk => Payload::SnapshotChunk(body.to_vec()),
            Opcode::SnapshotEnd => Payload::SnapshotEnd,
            Opcode::Input => Payload::Input(body.to_vec()),
            Opcode::Resize => {
                if body.len() != 4 {
                    return Err("Resize 载荷长度不对".to_string());
                }
                Payload::Resize {
                    cols: u16::from_be_bytes([body[0], body[1]]),
                    rows: u16::from_be_bytes([body[2], body[3]]),
                }
            }
            Opcode::Ack => {
                if body.len() != 4 {
                    return Err("Ack 载荷长度不对".to_string());
                }
                Payload::Ack {
                    seq: u32::from_be_bytes([body[0], body[1], body[2], body[3]]),
                }
            }
            Opcode::Error => Payload::Error(String::from_utf8_lossy(body).to_string()),
        };
        Ok(Some((
            Frame {
                opcode,
                stream_id,
                seq,
                payload,
            },
            HEADER_LEN + length,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 帧能编码再解回来() {
        let frame = Frame {
            opcode: Opcode::Output,
            stream_id: 7,
            seq: 42,
            payload: Payload::Output(b"hello \xe4\xb8\x96\xe7\x95\x8c".to_vec()),
        };
        let bytes = frame.encode();
        // 载荷是 "hello "（6 字节）+ "世界"（6 字节）= 12 字节。
        assert_eq!(bytes.len(), HEADER_LEN + 12);

        let (decoded, used) = Frame::decode(&bytes).unwrap().unwrap();
        assert_eq!(used, bytes.len());
        assert_eq!(decoded.opcode, Opcode::Output);
        assert_eq!(decoded.stream_id, 7);
        assert_eq!(decoded.seq, 42);
        assert_eq!(
            decoded.payload,
            Payload::Output(b"hello \xe4\xb8\x96\xe7\x95\x8c".to_vec())
        );
    }

    #[test]
    fn 数据不够时返回_none_而不是报错() {
        let frame = Frame {
            opcode: Opcode::Output,
            stream_id: 1,
            seq: 1,
            payload: Payload::Output(vec![0u8; 100]),
        };
        let bytes = frame.encode();
        // 半个头
        assert!(Frame::decode(&bytes[..8]).unwrap().is_none());
        // 头完整但载荷不全
        assert!(Frame::decode(&bytes[..HEADER_LEN + 50]).unwrap().is_none());
    }

    #[test]
    fn 头部不对会报错() {
        let mut bytes = Frame {
            opcode: Opcode::Output,
            stream_id: 1,
            seq: 1,
            payload: Payload::Output(vec![]),
        }
        .encode();
        bytes[0] = 0xff;
        assert!(Frame::decode(&bytes).is_err());

        let mut bytes = Frame {
            opcode: Opcode::Output,
            stream_id: 1,
            seq: 1,
            payload: Payload::Output(vec![]),
        }
        .encode();
        bytes[1] = 99;
        assert!(Frame::decode(&bytes).is_err());
    }

    #[test]
    fn resize_载荷是四字节() {
        let frame = Frame {
            opcode: Opcode::Resize,
            stream_id: 1,
            seq: 1,
            payload: Payload::Resize { cols: 120, rows: 40 },
        };
        let bytes = frame.encode();
        assert_eq!(bytes.len(), HEADER_LEN + 4);
        let (decoded, _) = Frame::decode(&bytes).unwrap().unwrap();
        assert_eq!(decoded.payload, Payload::Resize { cols: 120, rows: 40 });
    }

    #[test]
    fn ack_带已消费的序号() {
        let frame = Frame {
            opcode: Opcode::Ack,
            stream_id: 1,
            seq: 1,
            payload: Payload::Ack { seq: 999 },
        };
        let bytes = frame.encode();
        let (decoded, _) = Frame::decode(&bytes).unwrap().unwrap();
        assert_eq!(decoded.payload, Payload::Ack { seq: 999 });
    }

    #[test]
    fn 未知_opcode_会报错() {
        let mut bytes = Frame {
            opcode: Opcode::Output,
            stream_id: 1,
            seq: 1,
            payload: Payload::Output(vec![]),
        }
        .encode();
        bytes[2] = 0;
        bytes[3] = 99;
        assert!(Frame::decode(&bytes).is_err());
    }
}
