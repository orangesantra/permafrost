//! Print the native parity report. `../run.sh` diffs it against the wasm one.

fn main() {
    match pq_wasm::parity_report() {
        Ok(report) => println!("{report}"),
        Err(e) => {
            eprintln!("parity_report failed: {e:?}");
            std::process::exit(1);
        }
    }
}
