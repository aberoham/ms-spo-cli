#[tokio::main]
async fn main() {
    std::process::exit(ms_spo_cli::cli::execute().await);
}
