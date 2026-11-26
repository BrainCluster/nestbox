use nb_testbins::{check, finish, note};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    note(&format!("arch={} args={:?}", std::env::consts::ARCH, args));
    check(true, "always passes");
    check(std::env::current_dir().is_ok(), "has a working directory");
    finish()
}
