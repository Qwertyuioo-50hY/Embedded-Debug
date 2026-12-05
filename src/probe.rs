use crate::symbols::{print_register_detail, ElfSymbols, SvdMap};
use crate::ui;
use crate::wave::{Channel, WaveServer};
use probe_rs::config::{get_target_by_name, MemoryRegion, Target, TargetSelector};
use probe_rs::flashing::{download_file_with_options, DownloadOptions, Format};
use probe_rs::probe::list::Lister;
use probe_rs::probe::DebugProbeInfo;
use probe_rs::{MemoryInterface, Permissions, Session};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

struct ChipProfile {
    name: &'static str,
    base_target: &'static str,
    flash_base: u64,
    flash_size: u64,
    ram_base: u64,
    ram_size: u64,
    svd_file: &'static str,
}

const SUPPORTED_CHIPS: &[ChipProfile] = &[
    ChipProfile {
        name: "GD32F470",
        base_target: "STM32F429VETx",
        flash_base: 0x0800_0000,
        flash_size: 512 * 1024,
        ram_base: 0x2000_0000,
        ram_size: 192 * 1024,
        svd_file: "GD32F4xx.svd",
    },
    ChipProfile {
        name: "STM32F103C8T6",
        base_target: "STM32F103C8",
        flash_base: 0x0800_0000,
        flash_size: 64 * 1024,
        ram_base: 0x2000_0000,
        ram_size: 20 * 1024,
        svd_file: "STM32F103.svd",
    },
];

#[derive(Clone, Copy)]
enum SampleType {
    U8,
    U16,
    I16,
    U32,
    F32,
}

impl SampleType {
    fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "u8" => Some(Self::U8),
            "u16" => Some(Self::U16),
            "i16" => Some(Self::I16),
            "u32" => Some(Self::U32),
            "f32" => Some(Self::F32),
            _ => None,
        }
    }

    fn elem_size(self) -> usize {
        match self {
            Self::U8 => 1,
            Self::U16 | Self::I16 => 2,
            Self::U32 | Self::F32 => 4,
        }
    }
}

pub struct ProbeCtx {
    chip_idx: usize,
    probe_idx: usize,
    session: Option<Session>,
    elf: Option<ElfSymbols>,
    svd: Option<SvdMap>,
    svd_auto_tried: bool,
    wave: WaveServer,
    algo: String,
}

impl ProbeCtx {
    pub fn new() -> Self {
        Self {
            chip_idx: 0,
            probe_idx: 0,
            session: None,
            elf: None,
            svd: None,
            svd_auto_tried: false,
            wave: WaveServer::default(),
            algo: String::from("fft"),
        }
    }

    fn ensure_svd(&mut self) {
        if self.svd.is_none() && !self.svd_auto_tried {
            self.svd_auto_tried = true;
            let svd_file = SUPPORTED_CHIPS[self.chip_idx].svd_file;
            self.svd = SvdMap::try_auto_load(svd_file);
        }
    }

    pub fn exec(&mut self, cmd: &str, rest: &str) {
        let chip = &SUPPORTED_CHIPS[self.chip_idx];
        match cmd.to_ascii_lowercase().as_str() {
            "" | "-help" | "--help" | "-h" | "help" | "?" => {
                for l in help_lines() {
                    println!("  {}", l);
                }
            }
            "probe" => handle_probe_cmd(rest, &mut self.probe_idx),
            "chip" => {
                let prev = self.chip_idx;
                handle_chip_cmd(rest, &mut self.chip_idx);
                if self.chip_idx != prev {
                    self.svd = None;
                    self.svd_auto_tried = false;
                }
            }
            "elf" => handle_elf_cmd(rest, &mut self.elf),
            "svd" => {
                handle_svd_cmd(rest, &mut self.svd);
                if self.svd.is_some() {
                    self.svd_auto_tried = true;
                }
            }
            "flash" => {
                handle_flash_cmd(rest, self.probe_idx, chip, &mut self.elf, &mut self.session)
            }
            "attach" | "debug" => handle_attach_cmd(self.probe_idx, chip, &mut self.session),
            "status" => {
                for l in self.status_lines() {
                    println!("  {}", l);
                }
            }
            "halt" => handle_core_ctrl("halt", &mut self.session),
            "resume" | "run" => handle_core_ctrl("resume", &mut self.session),
            "reset" => handle_core_ctrl("reset", &mut self.session),
            "sym" => handle_sym_cmd(rest, &self.elf),
            "read" => handle_read_cmd(rest, &mut self.session, &self.elf),
            "write" => handle_write_cmd(rest, &mut self.session),
            "reg" => {
                self.ensure_svd();
                handle_reg_cmd(rest, &mut self.session, &self.svd);
            }
            "view" => handle_view_cmd(rest, &mut self.session, &self.elf, &mut self.wave, &self.algo),
            "algo" => handle_algo_cmd(rest, &mut self.algo, &mut self.wave),
            other => ui::err(&format!("dbg: '{}'", other)),
        }
    }

    pub fn status_lines(&mut self) -> Vec<String> {
        let conn = if let Some(sess) = self.session.as_mut() {
            sess.core(0)
                .ok()
                .and_then(|mut c| c.core_halted().ok())
                .map(|h| if h { "Halted" } else { "Running" })
                .unwrap_or("Linked")
        } else {
            "Idle"
        };
        let chip = SUPPORTED_CHIPS[self.chip_idx].name;
        let elf_n = self.elf.as_ref().map(|e| e.entries.len()).unwrap_or(0);
        let svd_s = match &self.svd {
            Some(s) => format!("{}", s.peripherals.len()),
            None => "lazy".to_string(),
        };
        vec![
            format!("Link  {} (#{})", conn, self.probe_idx),
            format!("Chip  {}", chip),
            format!("Algo  {}", self.algo.to_ascii_uppercase()),
            format!("Meta  ELF:{} | SVD:{}", elf_n, svd_s),
        ]
    }

    pub fn shutdown(&mut self) {
        self.wave.shutdown();
    }
}

impl Drop for ProbeCtx {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub fn help_lines() -> Vec<String> {
    vec![
        "probe [list|select n]  Probes".into(),
        "chip [name]            Target".into(),
        "elf|svd <path>         Load".into(),
        "flash [elf]            Program".into(),
        "attach                 Connect".into(),
        "halt|run|reset         Core".into(),
        "sym [kw]               Symbols".into(),
        "read|write             Memory".into(),
        "reg find|watch|set     Regs".into(),
        "algo fft|raw           DSP".into(),
        "view a && b            Plot".into(),
    ]
}

fn list_supported_probes() -> Vec<DebugProbeInfo> {
    Lister::new()
        .list_all()
        .into_iter()
        .filter(|p| {
            let t = p.probe_type().to_ascii_lowercase();
            p.vendor_id == 0x0483
                || p.vendor_id == 0x0d28
                || t.contains("stlink")
                || t.contains("st-link")
                || t.contains("dap")
                || t.contains("cmsis")
        })
        .collect()
}

fn build_chip_target(profile: &ChipProfile) -> Result<Target, String> {
    let mut target = get_target_by_name(profile.base_target).map_err(|e| format!("{}", e))?;
    target.name = profile.name.to_string();

    for region in &mut target.memory_map {
        match region {
            MemoryRegion::Nvm(nvm) if nvm.range.start == profile.flash_base => {
                nvm.range = profile.flash_base..(profile.flash_base + profile.flash_size);
            }
            MemoryRegion::Ram(ram) if ram.range.start == profile.ram_base => {
                ram.range = profile.ram_base..(profile.ram_base + profile.ram_size);
            }
            _ => {}
        }
    }
    Ok(target)
}

fn open_session(probe_idx: usize, profile: &ChipProfile) -> Result<Session, String> {
    let probes = list_supported_probes();
    if probes.is_empty() {
        return Err("No probe".to_string());
    }
    let info = probes
        .get(probe_idx)
        .ok_or_else(|| format!("Index #{} OOB", probe_idx))?;
    let probe = info.open().map_err(|e| format!("Open: {}", e))?;
    let target = build_chip_target(profile)?;
    probe
        .attach(TargetSelector::Specified(target), Permissions::default())
        .map_err(|e| format!("Attach {}: {}", profile.name, e))
}

fn handle_probe_cmd(arg: &str, probe_idx: &mut usize) {
    let mut parts = arg.split_whitespace();
    let sub = parts.next().unwrap_or("list").to_ascii_lowercase();
    match sub.as_str() {
        "list" => {
            let probes = list_supported_probes();
            if probes.is_empty() {
                println!("{}None{}", ui::DIM, ui::RESET);
                return;
            }
            for (i, p) in probes.iter().enumerate() {
                let mark = if i == *probe_idx { "*" } else { " " };
                println!(
                    "{}[{}] {} ({:04X}:{:04X}, {})",
                    mark,
                    i,
                    p.identifier,
                    p.vendor_id,
                    p.product_id,
                    p.probe_type()
                );
            }
        }
        "select" => {
            let Some(Ok(idx)) = parts.next().map(|s| s.parse::<usize>()) else {
                ui::err("probe select <n>");
                return;
            };
            let probes = list_supported_probes();
            if idx >= probes.len() {
                ui::err("Index OOB");
                return;
            }
            *probe_idx = idx;
            ui::ok(&format!("#{} {}", idx, probes[idx].identifier));
        }
        _ => ui::err("probe [list|select <n>]"),
    }
}

fn handle_chip_cmd(arg: &str, chip_idx: &mut usize) {
    if arg.is_empty() || arg.eq_ignore_ascii_case("list") {
        for (i, c) in SUPPORTED_CHIPS.iter().enumerate() {
            let mark = if i == *chip_idx { "*" } else { " " };
            println!(
                "{} {:<14} (Flash {}K, RAM {}K, {})",
                mark,
                c.name,
                c.flash_size / 1024,
                c.ram_size / 1024,
                c.svd_file
            );
        }
        return;
    }
    let q = arg.to_ascii_lowercase();
    if let Some((i, c)) = SUPPORTED_CHIPS
        .iter()
        .enumerate()
        .find(|(_, c)| {
            let n = c.name.to_ascii_lowercase();
            n == q || n.starts_with(&q)
        })
    {
        *chip_idx = i;
        ui::ok(&format!("chip={}", c.name));
    } else {
        let names = SUPPORTED_CHIPS
            .iter()
            .map(|c| c.name)
            .collect::<Vec<_>>()
            .join(" | ");
        ui::err(&format!("Chips: {}", names));
    }
}

fn clean_path_arg(arg: &str) -> PathBuf {
    PathBuf::from(arg.trim().trim_matches('"').trim_matches('\''))
}

fn handle_elf_cmd(arg: &str, elf: &mut Option<ElfSymbols>) {
    if arg.is_empty() {
        match elf {
            Some(e) => println!("ELF {} ({})", e.path, e.entries.len()),
            None => ui::err("elf <path>"),
        }
        return;
    }
    let path = clean_path_arg(arg);
    match ElfSymbols::load(&path) {
        Ok(loaded) => {
            ui::ok(&format!("ELF {} syms", loaded.entries.len()));
            *elf = Some(loaded);
        }
        Err(e) => ui::err(&e),
    }
}

fn handle_svd_cmd(arg: &str, svd: &mut Option<SvdMap>) {
    if arg.is_empty() {
        match svd {
            Some(s) => println!("SVD {} ({})", s.path, s.peripherals.len()),
            None => ui::err("svd <path>"),
        }
        return;
    }
    let path = clean_path_arg(arg);
    match SvdMap::load(&path) {
        Ok(loaded) => {
            ui::ok(&format!("SVD {} periphs", loaded.peripherals.len()));
            *svd = Some(loaded);
        }
        Err(e) => ui::err(&e),
    }
}

fn handle_flash_cmd(
    arg: &str,
    probe_idx: usize,
    profile: &ChipProfile,
    elf: &mut Option<ElfSymbols>,
    session: &mut Option<Session>,
) {
    let elf_path = if !arg.is_empty() {
        let p = clean_path_arg(arg);
        if let Ok(loaded) = ElfSymbols::load(&p) {
            *elf = Some(loaded);
        }
        p
    } else if let Some(ref e) = elf {
        PathBuf::from(&e.path)
    } else {
        ui::err("flash <file.elf>");
        return;
    };

    if !elf_path.is_file() {
        ui::err(&format!("Missing {}", elf_path.display()));
        return;
    }

    if session.is_none() {
        match open_session(probe_idx, profile) {
            Ok(s) => *session = Some(s),
            Err(e) => {
                ui::err(&e);
                return;
            }
        }
    }

    let Some(sess) = session.as_mut() else { return };
    println!("{}Flashing...{}", ui::DIM, ui::RESET);

    let mut opts = DownloadOptions::default();
    opts.verify = true;

    match download_file_with_options(sess, &elf_path, Format::Elf, opts) {
        Ok(()) => {
            if let Ok(mut core) = sess.core(0) {
                let _ = core.reset();
            }
            ui::ok(&format!("Flashed {}", profile.name));
        }
        Err(e) => ui::err(&format!("Flash: {}", e)),
    }
}

fn handle_attach_cmd(probe_idx: usize, profile: &ChipProfile, session: &mut Option<Session>) {
    *session = None;
    match open_session(probe_idx, profile) {
        Ok(mut s) => {
            let state = s
                .core(0)
                .ok()
                .and_then(|mut c| c.core_halted().ok())
                .map(|h| if h { "Halted" } else { "Running" })
                .unwrap_or("Linked");
            ui::ok(&format!("{} ({})", profile.name, state));
            *session = Some(s);
        }
        Err(e) => ui::err(&e),
    }
}

fn handle_core_ctrl(action: &str, session: &mut Option<Session>) {
    let Some(sess) = session.as_mut() else {
        ui::err("Not attached");
        return;
    };
    let Ok(mut core) = sess.core(0) else { return };
    match action {
        "halt" => match core.halt(Duration::from_millis(500)) {
            Ok(info) => ui::ok(&format!("Halted 0x{:08X}", info.pc)),
            Err(e) => ui::err(&e.to_string()),
        },
        "resume" => match core.run() {
            Ok(()) => ui::ok("Running"),
            Err(e) => ui::err(&e.to_string()),
        },
        "reset" => match core.reset() {
            Ok(()) => ui::ok("Reset"),
            Err(e) => ui::err(&e.to_string()),
        },
        _ => {}
    }
}

fn handle_sym_cmd(arg: &str, elf: &Option<ElfSymbols>) {
    let Some(ref e) = elf else {
        ui::err("No ELF");
        return;
    };
    let list = e.search(arg);
    if list.is_empty() {
        println!("{}None{}", ui::DIM, ui::RESET);
        return;
    }
    for s in list.into_iter().take(40) {
        println!("  0x{:08X}  {:>8}B  {:<4}  {}", s.addr, s.size, s.kind, s.name);
    }
}

fn parse_u64_num(s: &str) -> Result<u64, String> {
    let clean = s.trim().replace('_', "");
    if let Some(hex) = clean.strip_prefix("0x").or_else(|| clean.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).map_err(|_| format!("Num '{}'", s))
    } else {
        clean.parse::<u64>().map_err(|_| format!("Num '{}'", s))
    }
}

fn resolve_addr_and_default_size(
    target_str: &str,
    elf: &Option<ElfSymbols>,
) -> Result<(u64, Option<usize>), String> {
    if let Ok(addr) = parse_u64_num(target_str) {
        return Ok((addr, None));
    }
    if let Some(ref e) = elf {
        if let Some(sym) = e.exact(target_str) {
            let sz = if sym.size > 0 { Some(sym.size as usize) } else { None };
            return Ok((sym.addr, sz));
        }
    }
    Err(format!("Unknown '{}'", target_str))
}

fn handle_read_cmd(arg: &str, session: &mut Option<Session>, elf: &Option<ElfSymbols>) {
    let Some(sess) = session.as_mut() else {
        ui::err("Not attached");
        return;
    };
    let mut parts = arg.split_whitespace();
    let Some(target_s) = parts.next() else {
        ui::err("read <addr|sym> [len]");
        return;
    };
    let (addr, sym_sz) = match resolve_addr_and_default_size(target_s, elf) {
        Ok(v) => v,
        Err(e) => {
            ui::err(&e);
            return;
        }
    };
    let len: usize = match parts.next() {
        Some(s) => match parse_u64_num(s) {
            Ok(v) => v as usize,
            Err(e) => {
                ui::err(&e);
                return;
            }
        },
        None => sym_sz.unwrap_or(64).min(256),
    };
    if len == 0 {
        return;
    }

    let mut buf = vec![0u8; len];
    let Ok(mut core) = sess.core(0) else { return };
    if let Err(e) = core.read(addr, &mut buf) {
        ui::err(&e.to_string());
        return;
    }

    for (i, chunk) in buf.chunks(16).enumerate() {
        let hex_part = chunk
            .iter()
            .map(|b| format!("{:02X}", b))
            .collect::<Vec<_>>()
            .join(" ");
        println!("  0x{:08X}: {}", addr + (i * 16) as u64, hex_part);
    }
}

fn handle_write_cmd(arg: &str, session: &mut Option<Session>) {
    let Some(sess) = session.as_mut() else {
        ui::err("Not attached");
        return;
    };
    let mut parts = arg.split_whitespace();
    let (Some(addr_s), Some(val_s)) = (parts.next(), parts.next()) else {
        ui::err("write <addr> <u32>");
        return;
    };
    let (Ok(addr), Ok(val)) = (parse_u64_num(addr_s), parse_u64_num(val_s)) else {
        ui::err("Invalid args");
        return;
    };
    let Ok(mut core) = sess.core(0) else { return };
    match core.write_word_32(addr, val as u32) {
        Ok(()) => ui::ok(&format!("[0x{:08X}] = 0x{:08X}", addr, val as u32)),
        Err(e) => ui::err(&e.to_string()),
    }
}

fn handle_reg_cmd(arg: &str, session: &mut Option<Session>, svd: &Option<SvdMap>) {
    let Some(ref svd_map) = svd else {
        ui::err("No SVD");
        return;
    };
    let mut parts = arg.split_whitespace();
    let Some(first) = parts.next() else {
        ui::err("reg find <kw> | <P.R> | watch <P.R> [ms] | set <P.R>[.F] <val>");
        return;
    };

    match first.to_ascii_lowercase().as_str() {
        "find" => {
            let kw = parts.next().unwrap_or("");
            let matches = svd_map.find_regs(kw);
            if matches.is_empty() {
                println!("{}None{}", ui::DIM, ui::RESET);
                return;
            }
            for (p, r) in matches.into_iter().take(50) {
                println!(
                    "  {:<18} 0x{:08X}  {}",
                    format!("{}.{}", p.name, r.name),
                    r.addr,
                    r.desc
                );
            }
        }
        "watch" => {
            let Some(reg_spec) = parts.next() else {
                ui::err("reg watch <P.R> [ms]");
                return;
            };
            let interval_ms = parts
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(250)
                .max(30);
            let Some((p, r)) = svd_map.resolve(reg_spec) else {
                ui::err(&format!("Reg '{}'", reg_spec));
                return;
            };
            let Some(sess) = session.as_mut() else {
                ui::err("Not attached");
                return;
            };

            println!(
                "{}Watch {}.{} ({}ms, Enter to stop){}",
                ui::DIM,
                p.name,
                r.name,
                interval_ms,
                ui::RESET
            );
            let stop = Arc::new(AtomicBool::new(false));
            let stop_clone = Arc::clone(&stop);
            thread::spawn(move || {
                let mut dummy = String::new();
                let _ = io::stdin().read_line(&mut dummy);
                stop_clone.store(true, Ordering::Relaxed);
            });

            let mut last_val: Option<u32> = None;
            while !stop.load(Ordering::Relaxed) {
                match sess.core(0).and_then(|mut c| c.read_word_32(r.addr)) {
                    Ok(v) => {
                        if last_val != Some(v) {
                            print_register_detail(p, r, v);
                            last_val = Some(v);
                        }
                    }
                    Err(e) => {
                        ui::err(&e.to_string());
                        break;
                    }
                }
                thread::sleep(Duration::from_millis(interval_ms));
            }
        }
        "set" | "write" => {
            let (Some(spec), Some(val_s)) = (parts.next(), parts.next()) else {
                ui::err("reg set <P.R>[.F] <val>");
                return;
            };
            let Ok(input_val) = parse_u64_num(val_s) else {
                ui::err(&format!("Val '{}'", val_s));
                return;
            };
            let Some(sess) = session.as_mut() else {
                ui::err("Not attached");
                return;
            };

            let parts_dot: Vec<&str> = spec.split('.').collect();
            match parts_dot.as_slice() {
                [p_name, r_name] => {
                    let key = format!("{}.{}", p_name, r_name);
                    let Some((p, r)) = svd_map.resolve(&key) else {
                        ui::err(&format!("Reg '{}'", key));
                        return;
                    };
                    let Ok(mut core) = sess.core(0) else { return };
                    if let Err(e) = core.write_word_32(r.addr, input_val as u32) {
                        ui::err(&e.to_string());
                        return;
                    }
                    let rb = core.read_word_32(r.addr).unwrap_or(input_val as u32);
                    ui::ok(&key);
                    print_register_detail(p, r, rb);
                }
                [p_name, r_name, f_name] => {
                    let key = format!("{}.{}", p_name, r_name);
                    let Some((p, r)) = svd_map.resolve(&key) else {
                        ui::err(&format!("Reg '{}'", key));
                        return;
                    };
                    let Some(field) = r
                        .fields
                        .iter()
                        .find(|f| f.name.eq_ignore_ascii_case(f_name))
                    else {
                        ui::err(&format!("Field '{}'", f_name));
                        return;
                    };
                    let width = field.msb - field.lsb + 1;
                    let max_v = if width >= 32 {
                        u64::MAX
                    } else {
                        (1u64 << width) - 1
                    };
                    if input_val > max_v {
                        ui::err(&format!("Max 0x{:X}", max_v));
                        return;
                    }
                    let mask = (max_v as u32) << field.lsb;

                    let Ok(mut core) = sess.core(0) else { return };
                    let Ok(cur) = core.read_word_32(r.addr) else { return };
                    let next = (cur & !mask) | (((input_val as u32) << field.lsb) & mask);
                    if let Err(e) = core.write_word_32(r.addr, next) {
                        ui::err(&e.to_string());
                        return;
                    }
                    let rb = core.read_word_32(r.addr).unwrap_or(next);
                    ui::ok(spec);
                    print_register_detail(p, r, rb);
                }
                _ => ui::err("reg set <P.R>[.F] <val>"),
            }
        }
        other => {
            let reg_spec = if other.eq_ignore_ascii_case("read") {
                let Some(s) = parts.next() else { return };
                s
            } else {
                first
            };
            let Some((p, r)) = svd_map.resolve(reg_spec) else {
                ui::err(&format!("Reg '{}'", reg_spec));
                return;
            };
            let Some(sess) = session.as_mut() else {
                println!("{}.{} @ 0x{:08X}", p.name, r.name, r.addr);
                return;
            };
            match sess.core(0).and_then(|mut c| c.read_word_32(r.addr)) {
                Ok(val) => print_register_detail(p, r, val),
                Err(e) => ui::err(&e.to_string()),
            }
        }
    }
}

fn read_typed_samples(
    sess: &mut Session,
    addr: u64,
    byte_len: usize,
    stype: SampleType,
) -> Result<Vec<f64>, String> {
    let elem = stype.elem_size();
    if byte_len < elem {
        return Err(format!("Len {} < {}", byte_len, elem));
    }
    let aligned_len = (byte_len / elem) * elem;
    let mut raw = vec![0u8; aligned_len];
    let mut core = sess.core(0).map_err(|e| format!("{}", e))?;
    core.read(addr, &mut raw)
        .map_err(|e| format!("Read 0x{:08X}: {}", addr, e))?;

    let mut out = Vec::with_capacity(aligned_len / elem);
    for chunk in raw.chunks_exact(elem) {
        let v = match stype {
            SampleType::U8 => chunk[0] as f64,
            SampleType::U16 => u16::from_le_bytes([chunk[0], chunk[1]]) as f64,
            SampleType::I16 => i16::from_le_bytes([chunk[0], chunk[1]]) as f64,
            SampleType::U32 => u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as f64,
            SampleType::F32 => f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as f64,
        };
        out.push(v);
    }
    Ok(out)
}

fn handle_algo_cmd(arg: &str, algo: &mut String, wave: &mut WaveServer) {
    match arg.to_ascii_lowercase().as_str() {
        "fft" => {
            *algo = "fft".to_string();
            wave.update_algo("fft");
            ui::ok("algo=FFT");
        }
        "raw" => {
            *algo = "raw".to_string();
            wave.update_algo("raw");
            ui::ok("algo=RAW");
        }
        "" => println!("{}", algo.to_ascii_uppercase()),
        other => ui::err(&format!("algo '{}' (fft|raw)", other)),
    }
}

struct ViewSpec {
    target: String,
    len: Option<String>,
    stype: SampleType,
    fs: f64,
}

const DEFAULT_FS: f64 = 2_000_000.0;

fn parse_view_spec(seg: &str, elf: &Option<ElfSymbols>) -> Result<ViewSpec, String> {
    let mut tokens = seg.split_whitespace();
    let target = tokens.next().ok_or("Empty target")?.to_string();
    let mut stype = SampleType::U16;
    let mut nums: Vec<String> = Vec::new();
    for t in tokens {
        if let Some(st) = SampleType::parse(t) {
            stype = st;
        } else if t.parse::<f64>().is_ok() || parse_u64_num(t).is_ok() {
            nums.push(t.to_string());
        } else {
            return Err(format!("Arg '{}'", t));
        }
    }
    if nums.len() > 2 {
        return Err("Too many args".to_string());
    }
    let has_sym_size = matches!(resolve_addr_and_default_size(&target, elf), Ok((_, Some(_))));
    let (len, fs_s) = match nums.len() {
        0 => (None, None),
        1 if has_sym_size => (None, Some(nums[0].clone())),
        1 => (Some(nums[0].clone()), None),
        _ => (Some(nums[0].clone()), Some(nums[1].clone())),
    };
    let fs = match fs_s {
        Some(s) => s.parse::<f64>().map_err(|_| format!("fs '{}'", s))?,
        None => DEFAULT_FS,
    };
    Ok(ViewSpec {
        target,
        len,
        stype,
        fs,
    })
}

fn handle_view_cmd(
    arg: &str,
    session: &mut Option<Session>,
    elf: &Option<ElfSymbols>,
    wave: &mut WaveServer,
    algo: &str,
) {
    let Some(sess) = session.as_mut() else {
        ui::err("Not attached");
        return;
    };
    if arg.trim().is_empty() {
        ui::err("view <sym|addr> [len] [type] [fs] [&& ...]");
        return;
    }

    let mut channels: Vec<Channel> = Vec::new();
    for seg in arg.split("&&") {
        let spec = match parse_view_spec(seg, elf) {
            Ok(v) => v,
            Err(e) => {
                ui::err(&e);
                return;
            }
        };
        let (addr, sym_sz) = match resolve_addr_and_default_size(&spec.target, elf) {
            Ok(v) => v,
            Err(e) => {
                ui::err(&e);
                return;
            }
        };
        let byte_len = match spec.len.as_deref() {
            Some(s) => match parse_u64_num(s) {
                Ok(v) => v as usize,
                Err(e) => {
                    ui::err(&e);
                    return;
                }
            },
            None => match sym_sz {
                Some(sz) => sz,
                None => {
                    ui::err(&format!("{} needs len", spec.target));
                    return;
                }
            },
        };
        match read_typed_samples(sess, addr, byte_len, spec.stype) {
            Ok(data) => channels.push(Channel {
                name: spec.target,
                fs: spec.fs,
                data,
            }),
            Err(e) => {
                ui::err(&format!("{}: {}", spec.target, e));
                return;
            }
        }
    }

    let summary = channels
        .iter()
        .map(|c| format!("{}({})", c.name, c.data.len()))
        .collect::<Vec<_>>()
        .join(" | ");
    match wave.publish(algo, channels) {
        Ok(()) => ui::ok(&format!("{} [{}]", summary, algo.to_ascii_uppercase())),
        Err(e) => ui::err(&e),
    }
}
