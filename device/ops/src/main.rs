//! `summrise-ops`: the native Windows operations CLI. See `summrise_ops::cli`.

fn main() {
    let code = summrise_ops::cli::run(std::env::args_os());
    std::process::exit(code);
}
