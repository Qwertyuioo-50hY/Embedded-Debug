# SerialPort

Lightweight terminal tool for **Serial** + **SWD/JTAG (`probe-rs`)** debugging with a frameless multi-channel **Wave Viewer**.

## Architecture

```
serialport_cli (Rust CLI)                       viewer (Tauri 2 + Vue 3 + ECharts)
 ├─ serial  (SerialCtx, async RX)               ┌─────────────────────────────────┐
 ├─ dbg     (ProbeCtx, ELF/SVD, lazy load) ─WS─►│ Transparent rounded window      │
 └─ wave    (127.0.0.1:9527)                    │ Split channels · FFT/RAW · Cmd  │
                                                └─────────────────────────────────┘
```

## Tech Stack

- **CLI**: Rust, `serialport`, `probe-rs`, `object` (ELF), `roxmltree` (SVD), `tungstenite`
- **Viewer**: Tauri 2, Vue 3, TypeScript, ECharts (tree-shaken)dc- **Build**: Cargo + Vite (`build.ps1`, zero CMake, auto-clean intermediates)

## Roadmap

- [x] Unified terminal with `serial` / `dbg` prefixes & concurrent RX
- [x] GD32F470 target (via STM32F429 base), flash, attach, memory & SVD register tools
- [x] Multi-buffer split plot (`dbg view a && b`), FFT / RAW DSP
- [x] Frameless rounded viewer with `Ctrl+K` / `F1` inline-completion command bar
- [x] Release size compression, lazy SVD loading, two-column colored CLI
- [ ] Additional MCU profiles & live streaming trigger mode

## Build

```powershell:
.\build.ps1            # Build serialport_cli + viewer -> build\ (auto-clean intermediates)
.\build.ps1 cli        # CLI only
.\build.ps1 viewer     # Viewer only
```

## Quick Usage

```text
> help                                    # Two-column command list
> status                                  # Serial + Debugger status
> serial open COM3                        # Connect serial port
> serial send AT\r\n                      # Transmit data
> dbg elf firmware.elf                    # Load ELF symbols
> dbg attach                              # Non-intrusive SWD attach
> dbg view g_dac_a && g_dac_b             # Plot multiple buffers
```

**Viewer Shortcuts**: `Ctrl+K` / `Ctrl+P` / `F1` command bar (`Tab` / `→` complete, `Esc` close), double-click to reset zoom.
