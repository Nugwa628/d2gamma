//! `d2gamma-node`: D2Gamma's official game server ([`d2gamma_node`]).

fn main() -> std::process::ExitCode {
    d2gamma_node::main(d2gamma_node::NodeGame::own())
}
