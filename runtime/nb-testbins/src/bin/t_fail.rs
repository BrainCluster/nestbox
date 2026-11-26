use nb_testbins::{check, finish};

fn main() {
    check(true, "first point passes");
    check(false, "second point fails on purpose");
    finish()
}
