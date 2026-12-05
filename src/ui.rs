pub const GREEN: &str = "\x1b[32m";
pub const RED: &str = "\x1b[31m";
pub const CYAN: &str = "\x1b[36m";
pub const DIM: &str = "\x1b[90m";
pub const RESET: &str = "\x1b[0m";

pub fn ok(msg: &str) {
    println!("{GREEN}OK{RESET}  {msg}");
}

pub fn err(msg: &str) {
    println!("{RED}ERR{RESET} {msg}");
}

/// 以等宽两列输出纯英文表格（左列固定宽度 `col_w`）。
pub fn print_two_cols(
    left_title: &str,
    left: &[String],
    right_title: &str,
    right: &[String],
    col_w: usize,
) {
    println!(
        "{CYAN}{:<w$}{RESET} {DIM}|{RESET} {CYAN}{}{RESET}",
        left_title,
        right_title,
        w = col_w
    );
    let rows = left.len().max(right.len());
    for i in 0..rows {
        let l = left.get(i).map(String::as_str).unwrap_or("");
        let r = right.get(i).map(String::as_str).unwrap_or("");
        println!("{:<w$} {DIM}|{RESET} {}", l, r, w = col_w);
    }
}
