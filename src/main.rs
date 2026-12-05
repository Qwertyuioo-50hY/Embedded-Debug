mod probe;
mod serial;
mod symbols;
mod ui;
mod wave;

use std::io::{self, Write};

fn print_global_help() {
    ui::print_two_cols(
        "SERIAL (serial|sp)",
        &serial::help_lines(),
        "DBG (dbg)",
        &probe::help_lines(),
        32,
    );
    println!("{}Global: status | clear | help | exit{}", ui::DIM, ui::RESET);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| {
        matches!(
            a.to_ascii_lowercase().as_str(),
            "-help" | "--help" | "-h" | "/?"
        )
    }) {
        print_global_help();
        return;
    }

    println!(
        "{}########################################{}",
        ui::DIM,
        ui::RESET
    );
    let mut serial_ctx = serial::SerialCtx::new();
    let mut probe_ctx = probe::ProbeCtx::new();

    let stdin = io::stdin();
    let mut buf = String::new();

    loop {
        print!("> ");
        let _ = io::stdout().flush();

        buf.clear();
        match stdin.read_line(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = buf.trim();
        if line.is_empty() {
            continue;
        }

        let (prefix, rest) = split_first(line);
        match prefix.to_ascii_lowercase().as_str() {
            "serial" | "sp" | "com" => {
                let (cmd, args) = split_first(rest.trim_start());
                serial_ctx.exec(cmd, args);
            }
            "dbg" | "probe-rs" | "jtag" => {
                let (cmd, args) = split_first(rest.trim_start());
                probe_ctx.exec(cmd, args.trim());
            }
            "status" => {
                ui::print_two_cols(
                    "SERIAL",
                    &serial_ctx.status_lines(),
                    "DBG",
                    &probe_ctx.status_lines(),
                    32,
                );
            }
            "clear" | "cls" => {
                print!("\x1b[2J\x1b[3J\x1b[H");
                let _ = io::stdout().flush();
            }
            "help" | "-help" | "--help" | "-h" | "?" => print_global_help(),
            "exit" | "quit" | "q" => break,
            other => ui::err(&format!("Unknown '{}' (serial|dbg|status|clear|help)", other)),
        }
    }
}

fn split_first(s: &str) -> (&str, &str) {
    match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, ""),
    }
}

#[cfg(test)]
mod tests {
    use crate::serial::{parse_hex_bytes, unescape_ascii};
    use crate::symbols::SvdMap;
    use std::path::Path;

    #[test]
    fn test_serial_helpers() {
        assert_eq!(
            parse_hex_bytes("AA BB 01 0D 0A").unwrap(),
            vec![0xAA, 0xBB, 0x01, 0x0D, 0x0A]
        );
        assert_eq!(unescape_ascii("AT\\r\\n"), b"AT\r\n".to_vec());
    }

    #[test]
    fn test_svd_load_and_adc_lookup() {
        let p = Path::new("svd/GD32F4xx.svd");
        if p.is_file() {
            let svd = SvdMap::load(p).expect("load GD32F4xx.svd");
            let adc_regs = svd.find_regs("adc");
            assert!(!adc_regs.is_empty());
            assert!(svd.resolve("ADC0.CTL1").is_some() || svd.resolve("ADC0.RDATA").is_some());
        }
        let p_f1 = Path::new("svd/STM32F103.svd");
        if p_f1.is_file() {
            let svd = SvdMap::load(p_f1).expect("load STM32F103.svd");
            assert!(!svd.peripherals.is_empty());
            assert!(svd.resolve("RCC.CR").is_some());
            assert!(svd.resolve("GPIOA.CRL").is_some());
        }
        assert!(probe_rs::config::get_target_by_name("STM32F103C8").is_ok());
    }
}
