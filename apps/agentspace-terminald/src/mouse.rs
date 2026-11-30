//! 鼠标模式规范化。
//!
//! # 为什么需要
//!
//! Windows Terminal 有个「Win32 输入模式」：`ESC[?9001h`。
//! 应用发这个序列，Windows Terminal 就把**鼠标事件转成 VT 序列**发给应用。
//!
//! 一些 shell 的初始化脚本（比如 Windows Terminal 的 shell integration）会发它 ——
//! 于是同一个程序在 Windows Terminal 里点得动，在别的地方点不动。
//!
//! 我们的终端是 **ConPTY**（portable-pty）：它**不认识 9001h**，
//! 鼠标事件直接被丢掉 —— TUI 程序（Pi 等）点不动。
//!
//! # 做什么
//!
//! 看到 `ESC[?9001h` 就换成标准 VT 鼠标模式：
//!
//! ```text
//! ESC[?9001h  →  ESC[?1000h ESC[?1002h ESC[?1003h ESC[?1006h
//! ```
//!
//! 另外：xterm 的鼠标编码默认是 `DEFAULT`（X10 格式 `ESC[M` + 3 字节），
//! 而 DEFAULT 编码的事件走 **`triggerBinaryEvent`** —— **不进 `onData`**，
//! 前端根本收不到鼠标序列。
//! 只有程序显式开 `ESC[?1006h`（SGR 编码）时，事件才走 `onData` → Input 帧 → PTY。
//! 所以看到程序开了鼠标但没开 SGR，就替它补上 `ESC[?1006h`。

/// 鼠标模式规范化器。
pub struct MouseNormalizer {
    /// 程序开了鼠标吗
    mouse_on: bool,
    /// 已经发过 SGR 编码了吗
    sgr: bool,
    /// 上一批留下的尾巴（可能是半个私有模式序列）
    tail: Vec<u8>,
}

impl Default for MouseNormalizer {
    fn default() -> Self {
        Self::new()
    }
}

impl MouseNormalizer {
    /// 新建一个。
    pub fn new() -> Self {
        Self {
            mouse_on: false,
            sgr: false,
            tail: Vec::new(),
        }
    }

    /// 处理一批程序输出，返回应该转发给前端的字节。
    pub fn process(&mut self, chunk: &[u8]) -> Vec<u8> {
        let mut buf = std::mem::take(&mut self.tail);
        buf.extend_from_slice(chunk);
        let mut out = Vec::with_capacity(buf.len() + 32);
        let mut i = 0;
        while i < buf.len() {
            // 私有模式序列：`ESC[?` + 参数 + 结束字节（0x40..=0x7E）
            if buf[i] == 0x1b && i + 2 < buf.len() && buf[i + 1] == b'[' && buf[i + 2] == b'?' {
                let mut j = i + 3;
                while j < buf.len() && !(0x40..=0x7e).contains(&buf[j]) {
                    j += 1;
                }
                if j >= buf.len() {
                    // 序列不完整 —— 留到下一批
                    self.tail = buf[i..].to_vec();
                    break;
                }
                let params = &buf[i + 3..j];
                let final_byte = buf[j];
                if final_byte == b'h' {
                    match params {
                        b"9001" => {
                            // Win32 输入模式 → 标准 VT 鼠标 + SGR 编码
                            out.extend_from_slice(b"\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h");
                            self.mouse_on = true;
                            self.sgr = true;
                        }
                        b"1000" | b"1002" | b"1003" => {
                            out.extend_from_slice(&buf[i..=j]);
                            self.mouse_on = true;
                            self.sgr = false;
                        }
                        b"1006" => {
                            out.extend_from_slice(&buf[i..=j]);
                            self.sgr = true;
                        }
                        _ => out.extend_from_slice(&buf[i..=j]),
                    }
                } else if final_byte == b'l' {
                    out.extend_from_slice(&buf[i..=j]);
                    if matches!(params, b"9001" | b"1000" | b"1002" | b"1003" | b"1006") {
                        self.mouse_on = false;
                        self.sgr = false;
                    }
                } else {
                    out.extend_from_slice(&buf[i..=j]);
                }
                i = j + 1;
                continue;
            }
            out.push(buf[i]);
            i += 1;
        }
        out
    }

    /// 一批处理完了 —— 程序开了鼠标却没开 SGR 的话，补上 SGR。
    ///
    /// 补在批次末尾（而不是紧跟 `1000h`）—— 程序可能自己会发 `1006h`，
    /// 补早了会重复。重复发 `1006h` 无害（只是重设编码）。
    pub fn finish(&mut self) -> Option<Vec<u8>> {
        if self.mouse_on && !self.sgr {
            self.sgr = true;
            Some(b"\x1b[?1006h".to_vec())
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 把字节里的转义序列变成可读文本。
    fn show(bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes)
            .replace('\x1b', "ESC")
            .to_string()
    }

    #[test]
    fn win32_input_mode_becomes_vt_mouse() {
        let mut n = MouseNormalizer::new();
        let out = n.process(b"\x1b[?9001h");
        assert_eq!(show(&out), "ESC[?1000hESC[?1002hESC[?1003hESC[?1006h");
        assert!(n.mouse_on);
        assert!(n.sgr);
    }

    #[test]
    fn mouse_without_sgr_gets_sgr_appended() {
        let mut n = MouseNormalizer::new();
        let out = n.process(b"\x1b[?1000h\x1b[?1003h");
        assert_eq!(show(&out), "ESC[?1000hESC[?1003h");
        // 批次末尾补 SGR
        let extra = n.finish().expect("该补 SGR");
        assert_eq!(show(&extra), "ESC[?1006h");
    }

    #[test]
    fn mouse_with_sgr_is_left_alone() {
        let mut n = MouseNormalizer::new();
        let out = n.process(b"\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1004h\x1b[?1006h");
        assert_eq!(show(&out), "ESC[?1000hESC[?1002hESC[?1003hESC[?1004hESC[?1006h");
        // 不用补
        assert!(n.finish().is_none());
    }

    #[test]
    fn disabling_mouse_stops_the_patching() {
        let mut n = MouseNormalizer::new();
        n.process(b"\x1b[?1000h");
        assert!(n.finish().is_some());
        let out = n.process(b"\x1b[?1000l");
        assert_eq!(show(&out), "ESC[?1000l");
        assert!(!n.mouse_on);
        assert!(n.finish().is_none());
    }

    #[test]
    fn split_sequence_is_reassembled() {
        let mut n = MouseNormalizer::new();
        // 第一批只到 `ESC[?90`
        let first = n.process(b"\x1b[?90");
        assert!(first.is_empty());
        // 第二批补完
        let second = n.process(b"01h");
        assert_eq!(show(&second), "ESC[?1000hESC[?1002hESC[?1003hESC[?1006h");
    }

    #[test]
    fn ordinary_output_passes_through() {
        let mut n = MouseNormalizer::new();
        let out = n.process(b"hello\r\nworld");
        assert_eq!(out, b"hello\r\nworld");
    }
}
