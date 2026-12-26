fn main() {
    std::process::exit(dqxi_cli::main(std::env::args().skip(1).collect(), &[]));
}
