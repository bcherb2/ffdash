mod app;
mod cli;
mod output;

fn main() {
    let cli = cli::parse();
    app::run(cli);
}
