mod app;
mod cli;
mod doctor;
mod encode_cmd;
mod exit_code;
mod hooks;
mod output;
mod profiles_cmd;

fn main() {
    let cli = cli::parse();
    app::run(cli);
}
