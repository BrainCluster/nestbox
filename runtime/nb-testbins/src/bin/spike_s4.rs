//! Spike S4: do many child processes of an app survive in the background?
//! Usage: spike_s4 <children> <seconds>

#[cfg(not(target_os = "android"))]
fn main() {}

#[cfg(target_os = "android")]
fn main() {
    use nb_testbins::{check, fact, finish, note};
    use std::time::{Duration, Instant};

    let mut args = std::env::args().skip(1);
    let n: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(150);
    let secs: u64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(1800);

    let mut pids = Vec::new();
    for i in 0..n {
        // SAFETY: the child only sleeps (and every tenth one burns a little CPU).
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            loop {
                if i % 10 == 0 {
                    let t = Instant::now();
                    while t.elapsed() < Duration::from_millis(50) {}
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        if pid > 0 {
            pids.push(pid);
        }
    }
    fact("children_started", &format!("{}", pids.len()));

    let start = Instant::now();
    let mut alive = pids.len();
    let mut first_loss: Option<u64> = None;
    while start.elapsed().as_secs() < secs {
        std::thread::sleep(Duration::from_secs(10));
        // SAFETY: waitpid with WNOHANG on our own children.
        pids.retain(|&p| unsafe {
            let mut st = 0;
            let r = libc::waitpid(p, &mut st, libc::WNOHANG);
            if r == p {
                let how = if libc::WIFSIGNALED(st) {
                    libc::WTERMSIG(st)
                } else {
                    -1
                };
                note(&format!(
                    "t={}s child {p} died, signal {how}",
                    start.elapsed().as_secs()
                ));
                false
            } else {
                true
            }
        });
        if pids.len() != alive {
            first_loss.get_or_insert(start.elapsed().as_secs());
            alive = pids.len();
            note(&format!("t={}s alive={alive}", start.elapsed().as_secs()));
        }
    }
    fact("alive_at_end", &format!("{alive} of {n} after {secs}s"));
    fact(
        "first_loss_at",
        &first_loss
            .map(|s| format!("{s}s"))
            .unwrap_or_else(|| "never".into()),
    );
    for p in &pids {
        // SAFETY: killing our own children.
        unsafe { libc::kill(*p, libc::SIGKILL) };
    }
    check(true, "spike completed");
    finish()
}
