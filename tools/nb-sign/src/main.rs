//! ROM signing on the PC (card K5, docs/specs/container-layout.md section 3).
//!
//! ```text
//! nb-sign keygen <secret-key-file> <public-key-file>
//! nb-sign sign <secret-key-file> <file>          writes <file>.minisig
//! nb-sign verify <public-key-file> <file>        checks <file>.minisig
//! ```
//!
//! Keys and signatures are in minisign's format, so the `minisign` tool
//! reads and makes them too. The secret key never belongs in the
//! repository; `nb.py rom keygen` puts it in the user's profile.

use minisign::{KeyPair, PublicKeyBox, SecretKeyBox, SignatureBox};
use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::process::exit;

fn fail(msg: String) -> ! {
    eprintln!("nb-sign: {msg}");
    exit(1)
}

fn read(path: &str) -> Vec<u8> {
    fs::read(path).unwrap_or_else(|e| fail(format!("read {path}: {e}")))
}

fn read_text(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| fail(format!("read {path}: {e}")))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("keygen") if args.len() == 4 => {
            let (sk_path, pk_path) = (&args[2], &args[3]);
            if Path::new(sk_path).exists() {
                fail(format!("{sk_path} exists; not overwriting a key"));
            }
            // Unencrypted: signing runs from scripts. The file is protected
            // by where it lives; `minisign -C` can add a password later.
            // (generate_unencrypted_keypair leaves the checksum empty, so
            // the key would not load again; an empty password writes it.)
            let kp = KeyPair::generate_encrypted_keypair(Some(String::new()))
                .unwrap_or_else(|e| fail(format!("keygen: {e}")));
            let sk = kp.sk.to_box(Some("Nestbox ROM signing key")).unwrap_or_else(|e| fail(e.to_string()));
            let pk = kp.pk.to_box().unwrap_or_else(|e| fail(e.to_string()));
            if let Some(dir) = Path::new(sk_path).parent() {
                fs::create_dir_all(dir).unwrap_or_else(|e| fail(format!("create {}: {e}", dir.display())));
            }
            fs::write(sk_path, sk.to_string()).unwrap_or_else(|e| fail(format!("write {sk_path}: {e}")));
            fs::write(pk_path, pk.to_string()).unwrap_or_else(|e| fail(format!("write {pk_path}: {e}")));
            let id: String = kp.pk.keynum().iter().rev().map(|b| format!("{b:02X}")).collect();
            println!("key id {id}");
        }
        Some("sign") if args.len() == 4 => {
            let sk_box = SecretKeyBox::from_string(&read_text(&args[2])).unwrap_or_else(|e| fail(e.to_string()));
            // An empty password: the key is unencrypted, so no prompt.
            let sk = sk_box.into_secret_key(Some(String::new())).unwrap_or_else(|e| fail(e.to_string()));
            let data = read(&args[3]);
            let name = Path::new(&args[3]).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let sig = minisign::sign(None, &sk, Cursor::new(data), Some(&format!("file:{name}")), None)
                .unwrap_or_else(|e| fail(format!("sign: {e}")));
            let out = format!("{}.minisig", args[3]);
            fs::write(&out, sig.to_string()).unwrap_or_else(|e| fail(format!("write {out}: {e}")));
            println!("signed {}", args[3]);
        }
        Some("verify") if args.len() == 4 => {
            let pk = PublicKeyBox::from_string(&read_text(&args[2]))
                .and_then(|b| b.into_public_key())
                .unwrap_or_else(|e| fail(e.to_string()));
            let sig = SignatureBox::from_string(&read_text(&format!("{}.minisig", args[3])))
                .unwrap_or_else(|e| fail(e.to_string()));
            match minisign::verify(&pk, &sig, Cursor::new(read(&args[3])), true, false, false) {
                Ok(()) => println!("good signature"),
                Err(e) => fail(format!("bad signature: {e}")),
            }
        }
        _ => fail("usage: nb-sign keygen <secret> <public> | sign <secret> <file> | verify <public> <file>".into()),
    }
}
