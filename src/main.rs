mod app;
mod cli;
mod encode_cmd;
mod exit_code;
mod hooks;
mod output;

fn main() {
    let cli = cli::parse();
    app::run(cli);
}
