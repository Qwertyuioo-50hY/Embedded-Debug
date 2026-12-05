use object::{Object, ObjectSymbol, SymbolKind};
use roxmltree::Node;
use std::fs;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct SymEntry {
    pub name: String,
    pub addr: u64,
    pub size: u64,
    pub kind: &'static str,
}

#[derive(Default)]
pub struct ElfSymbols {
    pub path: String,
    pub entries: Vec<SymEntry>,
}

impl ElfSymbols {
    pub fn load(path: &Path) -> Result<Self, String> {
        let data = fs::read(path).map_err(|e| format!("Read ELF: {}", e))?;
        let file = object::File::parse(&*data).map_err(|e| format!("Parse ELF: {}", e))?;

        let mut entries = Vec::new();
        for sym in file.symbols() {
            if !sym.is_definition() || sym.address() == 0 {
                continue;
            }
            let Ok(name) = sym.name() else { continue };
            if name.is_empty() || name.starts_with('$') {
                continue;
            }
            let kind = match sym.kind() {
                SymbolKind::Data => "DATA",
                SymbolKind::Text => "FUNC",
                _ => continue,
            };
            entries.push(SymEntry {
                name: name.to_string(),
                addr: sym.address(),
                size: sym.size(),
                kind,
            });
        }
        entries.sort_by_key(|s| s.addr);
        Ok(Self {
            path: path.display().to_string(),
            entries,
        })
    }

    pub fn search(&self, keyword: &str) -> Vec<&SymEntry> {
        let kw = keyword.to_ascii_lowercase();
        self.entries
            .iter()
            .filter(|e| kw.is_empty() || e.name.to_ascii_lowercase().contains(&kw))
            .collect()
    }

    pub fn exact(&self, name: &str) -> Option<&SymEntry> {
        self.entries.iter().find(|e| e.name == name)
    }
}

#[derive(Clone, Debug)]
pub struct FieldDef {
    pub name: String,
    pub lsb: u32,
    pub msb: u32,
    pub desc: String,
}

#[derive(Clone, Debug)]
pub struct RegDef {
    pub name: String,
    pub offset: u64,
    pub addr: u64,
    pub desc: String,
    pub fields: Vec<FieldDef>,
}

#[derive(Clone, Debug)]
pub struct PeriphDef {
    pub name: String,
    pub base_addr: u64,
    pub desc: String,
    pub regs: Vec<RegDef>,
}

#[derive(Default)]
pub struct SvdMap {
    pub path: String,
    pub peripherals: Vec<PeriphDef>,
}

impl SvdMap {
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw_xml = fs::read_to_string(path).map_err(|e| format!("Read SVD: {}", e))?;
        let clean_xml = raw_xml.trim_start_matches('\u{feff}').trim_start();
        let doc = roxmltree::Document::parse(clean_xml)
            .map_err(|e| format!("Parse SVD: {}", e))?;

        let mut raw_periphs: Vec<(String, u64, String, Option<String>, Vec<RegDef>)> = Vec::new();

        for p_node in doc
            .descendants()
            .filter(|n| n.is_element() && n.has_tag_name("peripheral"))
        {
            let Some(name) = child_text(p_node, "name") else {
                continue;
            };
            let base_addr = child_text(p_node, "baseAddress")
                .and_then(|s| parse_svd_u64(&s))
                .unwrap_or(0);
            let desc = normalize_ws(child_text(p_node, "description").unwrap_or_default());
            let derived = p_node.attribute("derivedFrom").map(|s| s.to_string());

            let mut regs = Vec::new();
            if let Some(regs_node) = p_node
                .children()
                .find(|c| c.is_element() && c.has_tag_name("registers"))
            {
                parse_regs_node(regs_node, base_addr, &mut regs);
            }
            raw_periphs.push((name, base_addr, desc, derived, regs));
        }

        let mut peripherals = Vec::with_capacity(raw_periphs.len());
        for (name, base_addr, mut desc, derived, mut regs) in raw_periphs.clone() {
            if regs.is_empty() {
                if let Some(ref base_name) = derived {
                    if let Some((_, _, base_desc, _, base_regs)) = raw_periphs
                        .iter()
                        .find(|(n, _, _, _, _)| n.eq_ignore_ascii_case(base_name))
                    {
                        if desc.is_empty() {
                            desc = base_desc.clone();
                        }
                        regs = base_regs
                            .iter()
                            .map(|r| {
                                let mut c = r.clone();
                                c.addr = base_addr + c.offset;
                                c
                            })
                            .collect();
                    }
                }
            }
            regs.sort_by_key(|r| r.offset);
            peripherals.push(PeriphDef {
                name,
                base_addr,
                desc,
                regs,
            });
        }

        peripherals.sort_by_key(|p| p.base_addr);
        Ok(Self {
            path: path.display().to_string(),
            peripherals,
        })
    }

    pub fn try_auto_load(svd_file: &str) -> Option<Self> {
        let rel = format!("svd/{}", svd_file);
        let mut candidates = vec![
            std::path::PathBuf::from(&rel),
            std::path::PathBuf::from(format!("../{}", rel)),
            std::path::PathBuf::from(format!("E:/SerialPort/{}", rel)),
        ];
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join(&rel));
                if let Some(parent) = dir.parent() {
                    candidates.push(parent.join(&rel));
                }
            }
        }
        for c in candidates {
            if c.is_file() {
                if let Ok(m) = Self::load(&c) {
                    return Some(m);
                }
            }
        }
        None
    }

    pub fn find_regs(&self, keyword: &str) -> Vec<(&PeriphDef, &RegDef)> {
        let kw = keyword.to_ascii_lowercase();
        let mut out = Vec::new();
        for p in &self.peripherals {
            let p_match = p.name.to_ascii_lowercase().contains(&kw)
                || p.desc.to_ascii_lowercase().contains(&kw);
            for r in &p.regs {
                let full = format!("{}.{}", p.name, r.name).to_ascii_lowercase();
                if p_match
                    || full.contains(&kw)
                    || r.name.to_ascii_lowercase().contains(&kw)
                    || r.desc.to_ascii_lowercase().contains(&kw)
                {
                    out.push((p, r));
                }
            }
        }
        out
    }

    pub fn resolve(&self, periph_reg: &str) -> Option<(&PeriphDef, &RegDef)> {
        let (p_name, r_name) = periph_reg.split_once('.')?;
        let p = self
            .peripherals
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(p_name.trim()))?;
        let r = p
            .regs
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case(r_name.trim()))?;
        Some((p, r))
    }
}

fn child_text<'a>(node: Node<'a, 'a>, tag: &str) -> Option<String> {
    node.children()
        .find(|c| c.is_element() && c.has_tag_name(tag))
        .and_then(|c| c.text())
        .map(|s| s.trim().to_string())
}

fn normalize_ws(s: String) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_svd_u64(s: &str) -> Option<u64> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()
    } else {
        t.parse::<u64>().ok()
    }
}

fn parse_regs_node(regs_node: Node, base_addr: u64, out: &mut Vec<RegDef>) {
    for r_node in regs_node
        .children()
        .filter(|c| c.is_element() && c.has_tag_name("register"))
    {
        let Some(raw_name) = child_text(r_node, "name") else {
            continue;
        };
        let offset = child_text(r_node, "addressOffset")
            .and_then(|s| parse_svd_u64(&s))
            .unwrap_or(0);
        let desc = normalize_ws(child_text(r_node, "description").unwrap_or_default());

        let mut fields = Vec::new();
        if let Some(fields_node) = r_node
            .children()
            .find(|c| c.is_element() && c.has_tag_name("fields"))
        {
            for f_node in fields_node
                .children()
                .filter(|c| c.is_element() && c.has_tag_name("field"))
            {
                let Some(fname) = child_text(f_node, "name") else {
                    continue;
                };
                let fdesc = normalize_ws(child_text(f_node, "description").unwrap_or_default());
                if let Some((lsb, msb)) = parse_field_bits(f_node) {
                    fields.push(FieldDef {
                        name: fname,
                        lsb,
                        msb,
                        desc: fdesc,
                    });
                }
            }
        }
        fields.sort_by_key(|f| f.lsb);

        if let Some(dim) = child_text(r_node, "dim").and_then(|s| parse_svd_u64(&s)) {
            let inc = child_text(r_node, "dimIncrement")
                .and_then(|s| parse_svd_u64(&s))
                .unwrap_or(4);
            let indices: Vec<String> = child_text(r_node, "dimIndex")
                .map(|s| s.split(',').map(|x| x.trim().to_string()).collect())
                .unwrap_or_default();
            for i in 0..dim {
                let idx_s = indices
                    .get(i as usize)
                    .cloned()
                    .unwrap_or_else(|| i.to_string());
                let name = raw_name.replace("%s", &idx_s);
                let off = offset + i * inc;
                out.push(RegDef {
                    name,
                    offset: off,
                    addr: base_addr + off,
                    desc: desc.clone(),
                    fields: fields.clone(),
                });
            }
        } else {
            out.push(RegDef {
                name: raw_name,
                offset,
                addr: base_addr + offset,
                desc,
                fields,
            });
        }
    }
}

fn parse_field_bits(f_node: Node) -> Option<(u32, u32)> {
    if let (Some(bo), Some(bw)) = (
        child_text(f_node, "bitOffset").and_then(|s| parse_svd_u64(&s)),
        child_text(f_node, "bitWidth").and_then(|s| parse_svd_u64(&s)),
    ) {
        let lsb = bo as u32;
        let msb = lsb + (bw as u32).saturating_sub(1);
        return Some((lsb, msb));
    }
    if let (Some(lsb), Some(msb)) = (
        child_text(f_node, "lsb").and_then(|s| parse_svd_u64(&s)),
        child_text(f_node, "msb").and_then(|s| parse_svd_u64(&s)),
    ) {
        return Some((lsb as u32, msb as u32));
    }
    if let Some(br) = child_text(f_node, "bitRange") {
        let inner = br.trim().trim_start_matches('[').trim_end_matches(']');
        if let Some((m, l)) = inner.split_once(':') {
            if let (Ok(msb), Ok(lsb)) = (m.trim().parse::<u32>(), l.trim().parse::<u32>()) {
                return Some((lsb, msb));
            }
        }
    }
    None
}

pub fn print_register_detail(periph: &PeriphDef, reg: &RegDef, val: u32) {
    println!(
        "{}.{} @ 0x{:08X} = 0x{:08X} ({})  {}",
        periph.name, reg.name, reg.addr, val, val, reg.desc
    );
    if reg.fields.is_empty() {
        return;
    }
    for f in &reg.fields {
        let width = f.msb - f.lsb + 1;
        let mask = if width >= 32 {
            u32::MAX
        } else {
            (1u32 << width) - 1
        };
        let fval = (val >> f.lsb) & mask;
        if f.msb == f.lsb {
            println!("  [{:2}]    {:<14} = {:<6}  {}", f.lsb, f.name, fval, f.desc);
        } else {
            println!(
                "  [{:2}:{:2}] {:<14} = {:<6} (0x{:X})  {}",
                f.msb, f.lsb, f.name, fval, fval, f.desc
            );
        }
    }
}
