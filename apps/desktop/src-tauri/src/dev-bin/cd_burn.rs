//! Tries the CD writer on a real drive. See `--help`.

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn main() {
    if let Err(message) = tool::run() {
        eprintln!("{message}");
        std::process::exit(1);
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn main() {
    eprintln!("cd_burn only works on macOS, Windows and Linux.");
    std::process::exit(1);
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod tool {
    use std::path::PathBuf;

    use spiral_lib::cd_burn_tool::{burn, check, verify, BurnRequest};

    const HELP: &str = "Try Spiral's CD writer on a real drive.

Usage: cd_burn <command> --drive <disk> [options]

Commands:
  check    Print what the drive and its disc can do. Read-only.
  burn     Burn a disc of test tones: gapless tracks with CD-Text.
           The laser stays off unless --real-burn is given.
  verify   Read a burned disc back and compare it with what was sent.

Options:
  --drive <disk>   The drive. Always needed. macOS: as in `drutil status`, e.g. disk6.
                   Windows: its letter, e.g. D:.
                   Linux: its device, e.g. /dev/sr0.
  --dir <folder>   Where the test audio is kept. Needed by burn and verify.
  --claim          check: take the drive over first, as a burn does.
  --speed <kB/s>   burn: one of the speeds that check lists. Default: the fastest.
  --stretch <n>    burn: make every track n times as long.
  --real-burn      burn: turn the laser on. This uses up the disc for good.

Burning needs a build with SPIRAL_ENABLE_CD_BURNING=1.";

    pub fn run() -> Result<(), String> {
        let mut args = std::env::args().skip(1);
        let command = args.next().unwrap_or_default();
        let (mut drive, mut dir, mut speed) = (None, None, None);
        let (mut claim, mut real, mut stretch) = (false, false, 1);
        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or(format!("{arg} needs a value"));
            match arg.as_str() {
                "--drive" => drive = Some(value()?),
                "--dir" => dir = Some(PathBuf::from(value()?)),
                "--speed" => speed = Some(number(&value()?)?),
                "--stretch" => stretch = u64::from(number(&value()?)?),
                "--claim" => claim = true,
                "--real-burn" => real = true,
                _ => return Err(format!("Unknown option {arg}\n\n{HELP}")),
            }
        }
        if !matches!(command.as_str(), "check" | "burn" | "verify") {
            return Err(HELP.to_string());
        }
        let drive = drive.ok_or("Say which drive with --drive")?;
        if command == "check" {
            return check(&drive, claim);
        }
        let dir = dir.ok_or("Say where the test audio goes with --dir")?;
        if command == "verify" {
            return verify(&drive, &dir);
        }
        burn(&BurnRequest {
            drive_id: &drive,
            work_dir: &dir,
            real,
            speed,
            stretch,
        })
    }

    fn number(value: &str) -> Result<u16, String> {
        value.parse().map_err(|_| format!("Not a number: {value}"))
    }
}
