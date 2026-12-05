use crate::ui;
use serialport::{DataBits, FlowControl, Parity, SerialPort, SerialPortType, StopBits};
use std::io::{self, ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const MODE_ASCII: u8 = 0;
const MODE_HEX: u8 = 1;

type PortSlot = Arc<Mutex<Option<Box<dyn SerialPort>>>>;

pub struct SerialCtx {
    cfg: SerialConfig,
    port_slot: PortSlot,
    data_mode: Arc<AtomicU8>,
    running: Arc<AtomicBool>,
    rx_handle: Option<thread::JoinHandle<()>>,
}

impl SerialCtx {
    pub fn new() -> Self {
        let port_slot: PortSlot = Arc::new(Mutex::new(None));
        let data_mode = Arc::new(AtomicU8::new(MODE_ASCII));
        let running = Arc::new(AtomicBool::new(true));
        let rx_handle = spawn_rx_worker(
            Arc::clone(&port_slot),
            Arc::clone(&data_mode),
            Arc::clone(&running),
        );
        Self {
            cfg: SerialConfig::default(),
            port_slot,
            data_mode,
            running,
            rx_handle: Some(rx_handle),
        }
    }

    pub fn exec(&mut self, cmd: &str, rest: &str) {
        let port_slot = &self.port_slot;
        let data_mode = &self.data_mode;
        match cmd.to_ascii_lowercase().as_str() {
            "" | "-help" | "--help" | "-h" | "help" | "?" => {
                for l in help_lines() {
                    println!("  {}", l);
                }
            }
            "list" | "scan" => list_ports(),
            "config" | "status" => {
                for l in self.status_lines() {
                    println!("  {}", l);
                }
            }
            "set" => handle_set_command(rest.trim(), &mut self.cfg, port_slot),
            "open" => handle_open_command(rest.trim(), &mut self.cfg, port_slot),
            "close" => handle_close_command(port_slot),
            "mode" => handle_mode_command(rest.trim(), data_mode),
            "ascii" => handle_mode_command("ascii", data_mode),
            "hex" => handle_mode_command("hex", data_mode),
            "test" => handle_test_command(rest.trim(), port_slot),
            "ui" => handle_ui_command(rest, port_slot),
            "send" => {
                let payload = rest
                    .strip_prefix(' ')
                    .or_else(|| rest.strip_prefix('\t'))
                    .unwrap_or(rest.trim_start());
                handle_send_command(payload, port_slot, data_mode.load(Ordering::Relaxed));
            }
            other => ui::err(&format!("serial: '{}'", other)),
        }
    }

    pub fn status_lines(&self) -> Vec<String> {
        let conn = self
            .port_slot
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|p| p.name()))
            .unwrap_or_else(|| "Idle".to_string());
        let mode = if self.data_mode.load(Ordering::Relaxed) == MODE_HEX {
            "HEX"
        } else {
            "ASCII"
        };
        vec![
            format!("Link  {}", conn),
            format!("Port  {}", self.cfg.port_name.as_deref().unwrap_or("-")),
            format!(
                "Cfg   {}-{}{}{}",
                self.cfg.baud_rate,
                self.cfg.data_bits_str(),
                self.cfg.parity_short(),
                self.cfg.stop_bits_str()
            ),
            format!("Mode  {} | flow:{}", mode, self.cfg.flow_str()),
        ]
    }
}

impl Drop for SerialCtx {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Ok(mut guard) = self.port_slot.lock() {
            *guard = None;
        }
        if let Some(h) = self.rx_handle.take() {
            let _ = h.join();
        }
    }
}

pub fn help_lines() -> Vec<String> {
    vec![
        "list             Ports".into(),
        "open [PORT]      Connect".into(),
        "close            Disconnect".into(),
        "set <k> <v>      Config".into(),
        "mode ascii|hex   Encoding".into(),
        "send <data>      Transmit".into(),
        "test [x y]       Touch pkt".into(),
        "ui [dbg]         Draw UI".into(),
        "test [x y]       Touch pkt".into(),
        "ui [dbg]         Draw UI".into(),
        "status           Info".into(),
    ]
}

#[derive(Clone, Debug)]
struct SerialConfig {
    port_name: Option<String>,
    baud_rate: u32,
    data_bits: DataBits,
    stop_bits: StopBits,
    parity: Parity,
    flow_control: FlowControl,
}

impl Default for SerialConfig {
    fn default() -> Self {
        Self {
            port_name: None,
            baud_rate: 115200,
            data_bits: DataBits::Eight,
            stop_bits: StopBits::One,
            parity: Parity::None,
            flow_control: FlowControl::None,
        }
    }
}

impl SerialConfig {
    fn data_bits_str(&self) -> &'static str {
        match self.data_bits {
            DataBits::Five => "5",
            DataBits::Six => "6",
            DataBits::Seven => "7",
            DataBits::Eight => "8",
        }
    }

    fn stop_bits_str(&self) -> &'static str {
        match self.stop_bits {
            StopBits::One => "1",
            StopBits::Two => "2",
        }
    }

    fn parity_str(&self) -> &'static str {
        match self.parity {
            Parity::None => "none",
            Parity::Odd => "odd",
            Parity::Even => "even",
        }
    }

    fn parity_short(&self) -> &'static str {
        match self.parity {
            Parity::None => "N",
            Parity::Odd => "O",
            Parity::Even => "E",
        }
    }

    fn flow_str(&self) -> &'static str {
        match self.flow_control {
            FlowControl::None => "none",
            FlowControl::Software => "sw",
            FlowControl::Hardware => "hw",
        }
    }
}

fn list_ports() {
    match serialport::available_ports() {
        Ok(ports) if ports.is_empty() => println!("{}None{}", ui::DIM, ui::RESET),
        Ok(ports) => {
            for p in ports {
                let desc = match p.port_type {
                    SerialPortType::UsbPort(info) => {
                        let prod = info.product.unwrap_or_else(|| "USB".to_string());
                        format!("{:04X}:{:04X} {}", info.vid, info.pid, prod)
                    }
                    SerialPortType::BluetoothPort => "BT".to_string(),
                    SerialPortType::PciPort => "PCI".to_string(),
                    SerialPortType::Unknown => "COM".to_string(),
                };
                println!("  {:<8} [{}]", p.port_name, desc);
            }
        }
        Err(e) => ui::err(&e.to_string()),
    }
}

fn handle_set_command(args: &str, cfg: &mut SerialConfig, port_slot: &PortSlot) {
    let mut parts = args.split_whitespace();
    let (Some(key), Some(val)) = (parts.next(), parts.next()) else {
        ui::err("set <port|baud|databits|stopbits|parity|flow> <val>");
        return;
    };

    let key_lower = key.to_ascii_lowercase();
    let val_lower = val.to_ascii_lowercase();

    match key_lower.as_str() {
        "port" => {
            cfg.port_name = Some(val.to_string());
            ui::ok(&format!("port={}", val));
        }
        "baud" => {
            let Ok(baud) = val.parse::<u32>() else {
                ui::err(&format!("baud '{}'", val));
                return;
            };
            if baud == 0 {
                ui::err("baud > 0");
                return;
            }
            if let Ok(mut g) = port_slot.lock() {
                if let Some(p) = g.as_mut() {
                    if let Err(e) = p.set_baud_rate(baud) {
                        ui::err(&e.to_string());
                        return;
                    }
                }
            }
            cfg.baud_rate = baud;
            ui::ok(&format!("baud={}", baud));
        }
        "databits" => {
            let bits = match val_lower.as_str() {
                "5" => DataBits::Five,
                "6" => DataBits::Six,
                "7" => DataBits::Seven,
                "8" => DataBits::Eight,
                _ => {
                    ui::err("databits: 5|6|7|8");
                    return;
                }
            };
            if let Ok(mut g) = port_slot.lock() {
                if let Some(p) = g.as_mut() {
                    if let Err(e) = p.set_data_bits(bits) {
                        ui::err(&e.to_string());
                        return;
                    }
                }
            }
            cfg.data_bits = bits;
            ui::ok(&format!("databits={}", cfg.data_bits_str()));
        }
        "stopbits" => {
            let bits = match val_lower.as_str() {
                "1" => StopBits::One,
                "2" => StopBits::Two,
                _ => {
                    ui::err("stopbits: 1|2");
                    return;
                }
            };
            if let Ok(mut g) = port_slot.lock() {
                if let Some(p) = g.as_mut() {
                    if let Err(e) = p.set_stop_bits(bits) {
                        ui::err(&e.to_string());
                        return;
                    }
                }
            }
            cfg.stop_bits = bits;
            ui::ok(&format!("stopbits={}", cfg.stop_bits_str()));
        }
        "parity" => {
            let parity = match val_lower.as_str() {
                "none" | "n" => Parity::None,
                "odd" | "o" => Parity::Odd,
                "even" | "e" => Parity::Even,
                _ => {
                    ui::err("parity: none|odd|even");
                    return;
                }
            };
            if let Ok(mut g) = port_slot.lock() {
                if let Some(p) = g.as_mut() {
                    if let Err(e) = p.set_parity(parity) {
                        ui::err(&e.to_string());
                        return;
                    }
                }
            }
            cfg.parity = parity;
            ui::ok(&format!("parity={}", cfg.parity_str()));
        }
        "flow" => {
            let flow = match val_lower.as_str() {
                "none" => FlowControl::None,
                "software" | "soft" | "sw" => FlowControl::Software,
                "hardware" | "hard" | "hw" => FlowControl::Hardware,
                _ => {
                    ui::err("flow: none|sw|hw");
                    return;
                }
            };
            if let Ok(mut g) = port_slot.lock() {
                if let Some(p) = g.as_mut() {
                    if let Err(e) = p.set_flow_control(flow) {
                        ui::err(&e.to_string());
                        return;
                    }
                }
            }
            cfg.flow_control = flow;
            ui::ok(&format!("flow={}", cfg.flow_str()));
        }
        _ => ui::err(&format!("param '{}'", key)),
    }
}

fn handle_open_command(arg: &str, cfg: &mut SerialConfig, port_slot: &PortSlot) {
    let target_port = if !arg.trim().is_empty() {
        arg.trim().to_string()
    } else if let Some(ref p) = cfg.port_name {
        p.clone()
    } else {
        ui::err("open <COMx>");
        return;
    };

    let Ok(mut guard) = port_slot.lock() else { return };
    *guard = None;

    let builder = serialport::new(&target_port, cfg.baud_rate)
        .data_bits(cfg.data_bits)
        .stop_bits(cfg.stop_bits)
        .parity(cfg.parity)
        .flow_control(cfg.flow_control)
        .timeout(Duration::from_millis(20));

    match builder.open() {
        Ok(port) => {
            cfg.port_name = Some(target_port.clone());
            *guard = Some(port);
            ui::ok(&format!("{} ({})", target_port, cfg.baud_rate));
        }
        Err(e) => ui::err(&format!("{}: {}", target_port, e)),
    }
}

fn handle_close_command(port_slot: &PortSlot) {
    if let Ok(mut guard) = port_slot.lock() {
        if guard.take().is_some() {
            ui::ok("Closed");
        } else {
            ui::err("Not open");
        }
    }
}

fn handle_mode_command(arg: &str, data_mode: &Arc<AtomicU8>) {
    match arg.trim().to_ascii_lowercase().as_str() {
        "ascii" => {
            data_mode.store(MODE_ASCII, Ordering::Relaxed);
            ui::ok("ASCII");
        }
        "hex" => {
            data_mode.store(MODE_HEX, Ordering::Relaxed);
            ui::ok("HEX");
        }
        "" => {
            let cur = if data_mode.load(Ordering::Relaxed) == MODE_HEX {
                "HEX"
            } else {
                "ASCII"
            };
            println!("{}", cur);
        }
        other => ui::err(&format!("mode '{}'", other)),
    }
}

pub fn unescape_ascii(input: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut chars = input.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('r') => out.push(b'\r'),
                Some('n') => out.push(b'\n'),
                Some('t') => out.push(b'\t'),
                Some('0') => out.push(0),
                Some('\\') => out.push(b'\\'),
                Some(other) => {
                    out.push(b'\\');
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
                }
                None => out.push(b'\\'),
            }
        } else {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
    }
    out
}

pub fn parse_hex_bytes(input: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    for raw_token in input.split(|c: char| c.is_whitespace() || c == ',' || c == '-') {
        if raw_token.is_empty() {
            continue;
        }
        let token = raw_token
            .strip_prefix("0x")
            .or_else(|| raw_token.strip_prefix("0X"))
            .unwrap_or(raw_token);
        if token.is_empty() {
            return Err(format!("HEX '{}'", raw_token));
        }
        if token.len() == 1 {
            let b = u8::from_str_radix(token, 16).map_err(|_| format!("HEX '{}'", raw_token))?;
            bytes.push(b);
        } else if token.len() % 2 == 0 {
            let mut idx = 0;
            while idx < token.len() {
                let pair = &token[idx..idx + 2];
                let b = u8::from_str_radix(pair, 16).map_err(|_| format!("HEX '{}'", pair))?;
                bytes.push(b);
                idx += 2;
            }
        } else {
            return Err(format!("HEX len '{}'", raw_token));
        }
    }
    if bytes.is_empty() {
        return Err("Empty".to_string());
    }
    Ok(bytes)
}

fn format_hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{:02X}", b))
        .collect::<Vec<_>>()
        .join(" ")
}

fn handle_send_command(payload: &str, port_slot: &PortSlot, mode: u8) {
    if payload.is_empty() {
        ui::err("send <data>");
        return;
    }
    let bytes = if mode == MODE_HEX {
        match parse_hex_bytes(payload) {
            Ok(b) => b,
            Err(err) => {
                ui::err(&err);
                return;
            }
        }
    } else {
        unescape_ascii(payload)
    };

    let Ok(mut guard) = port_slot.lock() else { return };
    let Some(port) = guard.as_mut() else {
        ui::err("Not open");
        return;
    };

    match port.write_all(&bytes).and_then(|_| port.flush()) {
        Ok(_) => {
            if mode == MODE_HEX {
                ui::ok(&format!("TX {}B {}", bytes.len(), format_hex_bytes(&bytes)));
            } else {
                ui::ok(&format!(
                    "TX {}B {}",
                    bytes.len(),
                    String::from_utf8_lossy(&bytes).escape_default()
                ));
            }
        }
        Err(e) => ui::err(&e.to_string()),
    }
}

/// 向 TJC 屏幕发送完整静态 UI(复刻 MCU 的 draw_all,无数据态)。`ui dbg` 逐条显示并开启 bkcmd=3
fn build_ui_cmds() -> Vec<String> {
    fn rgb(r: u32, g: u32, b: u32) -> u32 {
        ((r & 0xF8) << 8) | ((g & 0xFC) << 3) | ((b & 0xF8) >> 3)
    }
    let (bg, header, card, plot_bg) = (rgb(10, 16, 28), rgb(16, 26, 44), rgb(18, 29, 48), rgb(8, 13, 22));
    let (btn, btn_act, border) = (rgb(26, 42, 68), rgb(36, 126, 255), rgb(48, 74, 114));
    let (grid, grid_zero) = (rgb(22, 36, 58), rgb(44, 68, 102));
    let (text, muted, cha, chb) = (rgb(236, 244, 255), rgb(128, 152, 186), rgb(0, 228, 255), rgb(255, 178, 0));
    let mut v: Vec<String> = Vec::new();
    let fill = |v: &mut Vec<String>, x: u32, y: u32, w: u32, h: u32, c: u32| v.push(format!("fill {x},{y},{w},{h},{c}"));
    let boxd = |v: &mut Vec<String>, x: u32, y: u32, w: u32, h: u32, c: u32, bd: u32| {
        v.push(format!("fill {x},{y},{w},{h},{c}"));
        v.push(format!("draw {x},{y},{},{},{bd}", x + w - 1, y + h - 1));
    };
    let txt = |v: &mut Vec<String>, x: u32, y: u32, w: u32, h: u32, fg: u32, b: u32, xc: u32, s: &str| {
        v.push(format!("xstr {x},{y},{w},{h},0,{fg},{b},{xc},1,1,\"{s}\""))
    };

    v.push(format!("cls {bg}"));
    fill(&mut v, 0, 0, 800, 44, header);
    v.push(format!("line 0,43,799,43,{border}"));
    txt(&mut v, 14, 7, 380, 30, text, header, 0, "GD32F470 FFT SEPARATOR");
    boxd(&mut v, 470, 7, 114, 30, btn, border);
    txt(&mut v, 472, 9, 110, 26, cha, btn, 1, "FONT:0");
    fill(&mut v, 600, 6, 190, 32, header);
    v.push(format!("cirs 612,22,6,{cha}"));
    txt(&mut v, 624, 8, 164, 28, cha, header, 0, "IDLE");

    boxd(&mut v, 12, 52, 496, 340, card, border);
    boxd(&mut v, 22, 58, 132, 30, btn_act, border);
    txt(&mut v, 24, 60, 128, 26, text, btn_act, 1, "DUAL WAVE");
    boxd(&mut v, 162, 58, 132, 30, btn, border);
    txt(&mut v, 164, 60, 128, 26, text, btn, 1, "FFT SPEC");
    txt(&mut v, 304, 60, 194, 26, muted, card, 2, "A':CYN  B':AMB");

    boxd(&mut v, 24, 96, 472, 282, plot_bg, border);
    for i in 1..8u32 {
        let gx = 24 + 472 * i / 8;
        v.push(format!("line {gx},97,{gx},376,{grid}"));
    }
    for i in 1..4u32 {
        let gy = 96 + 282 * i / 4;
        let c = if i == 2 { grid_zero } else { grid };
        v.push(format!("line 25,{gy},494,{gy},{c}"));
    }
    txt(&mut v, 104, 221, 312, 32, muted, plot_bg, 1, "PRESS [RUN] TO CAPTURE");

    for (y, col, name) in [(52u32, cha, "CH-A' (PA4)"), (172, chb, "CH-B' (PA5)")] {
        boxd(&mut v, 518, y, 270, 112, card, border);
        fill(&mut v, 518, y, 5, 112, col);
        txt(&mut v, 532, y + 8, 150, 24, col, card, 0, name);
        txt(&mut v, 532, y + 44, 240, 30, muted, card, 0, "---.--- kHz");
    }
    boxd(&mut v, 518, 292, 270, 100, card, border);
    txt(&mut v, 532, 300, 150, 24, muted, card, 0, "PHASE (B'-A')");
    txt(&mut v, 676, 298, 102, 28, chb, card, 2, "0 deg");
    fill(&mut v, 532, 336, 242, 44, card);
    boxd(&mut v, 532, 346, 242, 18, plot_bg, border);
    v.push(format!("cirs 534,355,8,{chb}"));
    txt(&mut v, 532, 366, 40, 18, muted, card, 0, "0");
    txt(&mut v, 632, 366, 42, 18, muted, card, 1, "90");
    txt(&mut v, 726, 366, 48, 18, muted, card, 2, "180");

    let btns: [(u32, u32, &str, u32); 8] = [
        (12, 192, "RUN / SEPARATE", btn_act),
        (214, 74, "-15", btn),
        (296, 74, "-5", btn),
        (378, 74, "0 deg", btn),
        (460, 74, "90 deg", btn),
        (542, 78, "180 deg", btn),
        (628, 74, "+5", btn),
        (710, 78, "+15", btn),
    ];
    for (x, w, label, c) in btns {
        boxd(&mut v, x, 402, w, 66, c, border);
        txt(&mut v, x + 3, 418, w - 6, 34, text, c, 1, label);
    }
    v
}

fn handle_ui_command(arg: &str, port_slot: &PortSlot) {
    let dbg = arg.trim().eq_ignore_ascii_case("dbg");
    let mut cmds = build_ui_cmds();
    cmds.insert(0, format!("bkcmd={}", if dbg { 3 } else { 0 }));
    let mut total = 0;
    for c in &cmds {
        let mut buf = c.as_bytes().to_vec();
        buf.extend_from_slice(&[0xFF, 0xFF, 0xFF]);
        {
            let Ok(mut guard) = port_slot.lock() else { return };
            let Some(port) = guard.as_mut() else {
                ui::err("Not open");
                return;
            };
            if let Err(e) = port.write_all(&buf).and_then(|_| port.flush()) {
                ui::err(&e.to_string());
                return;
            }
        }
        total += buf.len();
        if dbg {
            println!("{}TX{} {}", ui::DIM, ui::RESET, c);
        }
        let ms = if c.starts_with("cls") { 20 } else if dbg { 30 } else { 4 };
        thread::sleep(Duration::from_millis(ms));
    }
    ui::ok(&format!("TX {}B, {} cmds", total, cmds.len()));
}

/// 模拟 TJC 触摸上报包: 67 XH XL YH YL 01 FF FF FF (默认点 RUN 按钮)
fn handle_test_command(args: &str, port_slot: &PortSlot) {
    let nums: Vec<u16> = args.split_whitespace().filter_map(|s| s.parse().ok()).collect();
    let (x, y) = match nums.as_slice() {
        [] => (100u16, 430u16),
        [x, y] => (*x, *y),
        _ => {
            ui::err("test [x y]");
            return;
        }
    };
    let bytes = [
        0x67,
        (x >> 8) as u8,
        x as u8,
        (y >> 8) as u8,
        y as u8,
        0x01,
        0xFF,
        0xFF,
        0xFF,
    ];
    let Ok(mut guard) = port_slot.lock() else { return };
    let Some(port) = guard.as_mut() else {
        ui::err("Not open");
        return;
    };
    match port.write_all(&bytes).and_then(|_| port.flush()) {
        Ok(_) => ui::ok(&format!(
            "TX {}B {} (x={} y={})",
            bytes.len(),
            format_hex_bytes(&bytes),
            x,
            y
        )),
        Err(e) => ui::err(&e.to_string()),
    }
}

fn spawn_rx_worker(
    port_slot: PortSlot,
    data_mode: Arc<AtomicU8>,
    running: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut temp = [0u8; 256];
        let mut packet = Vec::with_capacity(512);

        while running.load(Ordering::Relaxed) {
            packet.clear();
            let mut fatal_err: Option<io::Error> = None;
            let mut has_open_port = false;

            if let Ok(mut guard) = port_slot.lock() {
                if let Some(port) = guard.as_mut() {
                    has_open_port = true;
                    loop {
                        match port.read(&mut temp) {
                            Ok(0) => break,
                            Ok(n) => {
                                packet.extend_from_slice(&temp[..n]);
                                if packet.len() >= 1024 {
                                    break;
                                }
                            }
                            Err(ref e)
                                if e.kind() == ErrorKind::TimedOut
                                    || e.kind() == ErrorKind::WouldBlock =>
                            {
                                break;
                            }
                            Err(e) => {
                                fatal_err = Some(e);
                                break;
                            }
                        }
                    }
                    if fatal_err.is_some() {
                        *guard = None;
                    }
                }
            }

            if !packet.is_empty() {
                let mode = data_mode.load(Ordering::Relaxed);
                if mode == MODE_HEX {
                    print!(
                        "\r{}RX {}B{} {}\n> ",
                        ui::CYAN,
                        packet.len(),
                        ui::RESET,
                        format_hex_bytes(&packet)
                    );
                } else {
                    let text = String::from_utf8_lossy(&packet);
                    let display = text.trim_end_matches(&['\r', '\n'][..]);
                    print!(
                        "\r{}RX {}B{} {}\n> ",
                        ui::CYAN,
                        packet.len(),
                        ui::RESET,
                        display
                    );
                }
                let _ = io::stdout().flush();
            }

            if let Some(err) = fatal_err {
                print!("\r{}ERR{} Lost: {}\n> ", ui::RED, ui::RESET, err);
                let _ = io::stdout().flush();
            }

            if !has_open_port {
                thread::sleep(Duration::from_millis(50));
            } else if packet.is_empty() {
                thread::sleep(Duration::from_millis(15));
            }
        }
    })
}
