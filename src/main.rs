mod app;
mod cli;
mod encode_cmd;
mod exit_code;
mod output;

fn main() {
    let cli = cli::parse();
    app::run(cli);
}
