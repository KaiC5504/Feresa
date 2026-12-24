//! What no chat may do on the Mac, which its commands reach over ssh. What a script does there is
//! caught as it runs, by the window (`electron/simulator/watch.sh`).

use super::Protected;
use super::reader::Reader;
use crate::commands::{Command, Shell, Word, is_shell, split};
use crate::programs::{MAC, past_ssh_to};

const EMULATOR: &str = "Feresa stopped this: Android emulators never run on the Mac, nor get installed there. Use one on this PC.";
const SHOWS: &str = "Feresa stopped this: it opens Simulator.app on the Mac's own screen, where nothing may show. The simulator runs without it: use simulator_open, then simulator_look and simulator_act.";
const BY_HAND: &str = "Feresa stopped this: the owner follows the simulator in the session's tab. Use simulator_open, which starts it, and simulator_look for its picture. Installing and launching an app with simctl still works.";

/// A command in a command is read this deep.
const NESTED: usize = 8;

impl Reader<'_> {
    /// `rest` is what ssh is given, and `input` what it reads.
    pub(super) fn on_mac(&self, rest: &[Word], input: &str) -> Option<String> {
        let texts = rest.iter().map(|word| word.text.as_str());
        let there = &rest[past_ssh_to(texts, MAC)?..];
        let there = match there.split_first() {
            Some((first, command)) if first.text == "--" => command,
            _ => there,
        };
        let line: Vec<String> = there.iter().map(|word| self.first_value(word)).collect();
        let tab = self.protected.instead.browser;
        judge(&line.join(" "), input, tab, 0).map(str::to_owned)
    }
}

/// `tab` is whether Feresa can show a simulator now.
fn judge(line: &str, input: &str, tab: bool, depth: usize) -> Option<&'static str> {
    if depth == NESTED {
        return None;
    }
    let commands = split(line, Shell::Bash);
    if commands.is_empty() {
        return match input.trim().is_empty() {
            true => None,
            false => judge(input, "", tab, depth + 1),
        };
    }
    let nothing = Protected::default();
    let mut reader = Reader::new(Shell::Bash, "~", &nothing);
    (0..commands.len()).find_map(|at| {
        let found = command(&reader, &commands[at], input, tab, depth);
        // For the variables it sets.
        reader.step(&commands, at);
        found
    })
}

fn command(
    reader: &Reader,
    command: &Command,
    input: &str,
    tab: bool,
    depth: usize,
) -> Option<&'static str> {
    let words = reader.without_prefix(&command.words);
    let (first, rest) = words.split_first()?;
    let bare = first.open && !first.quoted;
    let first = reader.first_value(first);
    let name = first.rsplit('/').next().unwrap_or_default().to_lowercase();
    let args: Vec<String> = rest.iter().map(|word| reader.first_value(word)).collect();
    let within = |line: &str, input: &str| judge(line, input, tab, depth + 1);
    // A variable may hold a program with its first arguments.
    if bare && first.contains(' ') {
        return within(&format!("{first} {}", quoted(&args)), input);
    }
    match name.as_str() {
        "caffeinate" | "xcrun" | "arch" => {
            const WITH_VALUE: [&str; 6] =
                ["--sdk", "-sdk", "--toolchain", "-toolchain", "-t", "-w"];
            let mut at = 0;
            while let Some(option) = args.get(at).filter(|it| it.starts_with('-')) {
                at += if WITH_VALUE.contains(&option.as_str()) {
                    2
                } else {
                    1
                };
            }
            let run = quoted(args.get(at..).unwrap_or_default());
            return if run.is_empty() {
                None
            } else {
                within(&run, input)
            };
        }
        "eval" => return within(&args.join(" "), input),
        // Runs what it reads.
        "mac-run" => return within("", input),
        _ if is_shell(&name) => {
            let short = |it: &String| it.starts_with('-') && !it.starts_with("--");
            let mut options = args.iter().take_while(|it| it.starts_with('-'));
            let reads = options.any(|it| short(it) && it.contains('s'));
            return match args.iter().position(|it| short(it) && it.ends_with('c')) {
                Some(at) => within(args.get(at + 1)?, input),
                None if reads || args.iter().all(|it| it.starts_with('-')) => within("", input),
                None => None,
            };
        }
        _ => {}
    }
    let lower: Vec<String> = args.iter().map(|it| it.to_lowercase()).collect();
    let says = |texts: &[&str]| {
        let has = |arg: &String| texts.iter().any(|text| arg.contains(text));
        lower.iter().any(has)
    };
    let is = |texts: &[&str]| lower.iter().any(|arg| texts.contains(&arg.as_str()));
    match name.as_str() {
        "open" => {
            let app = |arg: &String| {
                let name = arg.trim_end_matches('/').rsplit('/').next();
                let names = ["simulator", "simulator.app", "com.apple.iphonesimulator"];
                name.is_some_and(|name| names.contains(&name))
            };
            lower.iter().any(app).then_some(SHOWS)
        }
        "osascript" if says(&["simulator"]) => {
            // It may also quit the app, or ask whether it runs.
            let mut said = lower
                .iter()
                .flat_map(|arg| arg.split(|c: char| !c.is_alphabetic()));
            said.any(|word| ["activate", "launch", "open", "reopen", "run"].contains(&word))
                .then_some(SHOWS)
        }
        "simulator" if first.contains("Simulator.app/") => Some(SHOWS),
        "flutter" if lower.first().is_some_and(|it| it == "emulators") => {
            if is(&["--launch"]) && says(&["ios", "apple"]) {
                Some(SHOWS)
            } else {
                is(&["--launch", "--create"]).then_some(EMULATOR)
            }
        }
        "emulator" => (!says(&["-list-avds", "-version", "-help"])).then_some(EMULATOR),
        "avdmanager" if is(&["create"]) => Some(EMULATOR),
        "sdkmanager" if !says(&["--uninstall", "--list"]) => {
            says(&["emulator", "system-images"]).then_some(EMULATOR)
        }
        "brew" if is(&["install", "reinstall"]) => {
            says(&["emulator", "genymotion"]).then_some(EMULATOR)
        }
        "simctl" if tab => {
            let starts = is(&["boot"]) || is(&["bootstatus"]) && is(&["-b"]);
            let pictures = is(&["io"]) && is(&["screenshot", "recordvideo"]);
            (starts || pictures).then_some(BY_HAND)
        }
        // Any other virtual machine may run in QEMU too.
        _ if name.starts_with("qemu-system-") => {
            (is(&["-avd"]) || first.contains("/emulator/")).then_some(EMULATOR)
        }
        _ => None,
    }
}

/// The words as a line that is split into the same words again.
fn quoted(words: &[String]) -> String {
    let quoted = words
        .iter()
        .map(|it| format!("'{}'", it.replace('\'', r"'\''")));
    quoted.collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::super::instead::Instead;
    use super::super::{Protected, judge};
    use super::*;

    fn told(command: &str, shell: Shell, browser: bool) -> Option<String> {
        let instead = Instead {
            browser,
            ..Instead::default()
        };
        let protected = Protected {
            instead,
            ..Protected::default()
        };
        judge(command, shell, r"Q:\Repos\app", &protected)
    }

    #[test]
    fn an_emulator_never_gets_on_the_mac() {
        for command in [
            "ssh mac emulator -avd Pixel_9",
            "ssh -o BatchMode=yes me@mac '$ANDROID_HOME/emulator/emulator @Pixel_9 &'",
            "ssh mac 'cd app && nohup ~/sdk/emulator/emulator -avd x > /dev/null 2>&1 &'",
            "ssh mac \"yes | sdkmanager 'system-images;android-36;google_apis;arm64-v8a'\"",
            "ssh mac 'echo no | avdmanager create avd -n x -k y'",
            "ssh mac brew install --cask android-commandlinetools genymotion",
            "ssh mac 'flutter emulators --launch Pixel_9'",
            "ssh mac '~/.mac-dev/bin/mac-run sim' <<'E'\n{\nset -e\nemulator -avd x\n}\nE",
            "ssh mac bash -s <<E\nqemu-system-aarch64 -avd x\nE",
            "cat <<'E' | ssh mac\nif true; then emulator -avd x; fi\nE",
            "echo 'emulator -avd x' | ssh mac bash",
            "C='emulator -avd x'; ssh mac \"$C\"",
            "ssh mac bash -s <<'E' | tee a.log\nemulator -avd x\nE",
            "ssh mac bash <<< 'emulator -avd x'",
            "ssh mac '~/sdk/emulator/qemu/darwin-aarch64/qemu-system-aarch64 @x'",
            "bash -c \"ssh mac 'bash -lc \\\"emulator -avd x\\\"'\"",
        ] {
            let refusal = told(command, Shell::Bash, false);
            assert_eq!(refusal.as_deref(), Some(EMULATOR), "{command}");
        }
        for command in [
            "@'\nemulator -avd x\n'@ | ssh mac bash",
            "$s = @'\nemulator -avd x\n'@; $s | ssh mac '~/.mac-dev/bin/mac-run plain'",
            "ssh.exe mac 'emulator -avd x'",
        ] {
            let refusal = told(command, Shell::PowerShell, false);
            assert_eq!(refusal.as_deref(), Some(EMULATOR), "{command}");
        }
    }

    #[test]
    fn simulator_app_is_never_opened() {
        for command in [
            "ssh mac open -a Simulator",
            "ssh mac 'open -ga simulator.app --args -CurrentDeviceUDID x'",
            "ssh mac 'open \"$(xcode-select -p)/Applications/Simulator.app\"'",
            "ssh mac open -b com.apple.iphonesimulator",
            "ssh mac bash -s <<'E' 2>&1 | grep x\nopen -a Simulator\nE",
            "ssh mac 'X=/a/Xcode.app/b/Simulator.app/Contents/MacOS/Simulator; $X &'",
            "ssh mac 'flutter emulators --launch apple_ios_simulator'",
            "ssh mac \"osascript -e 'tell application \\\"Simulator\\\" to activate'\"",
        ] {
            let refusal = told(command, Shell::Bash, false);
            assert_eq!(refusal.as_deref(), Some(SHOWS), "{command}");
        }
    }

    #[test]
    fn a_simulator_is_started_and_seen_in_its_tab() {
        for command in [
            "ssh mac xcrun simctl boot E1A5",
            "ssh mac 'simctl bootstatus E1A5 -b'",
            "ssh mac 'xcrun simctl io booted screenshot - ' > a.png",
            "ssh mac 'xcrun --sdk iphonesimulator simctl io E1A5 recordVideo a.mov'",
            "ssh mac '~/.mac-dev/bin/mac-run sim' <<'E'\nboot() { xcrun simctl boot \"$1\"; }\nboot x\nE",
            "ssh mac '~/.mac-dev/bin/mac-run sim' <<'E' 2>&1 | tail -20\nxcrun simctl boot x\nE",
            "ssh mac 'bash -lc \"~/.mac-dev/bin/mac-run sim\"' <<'E'\nbash -c 'xcrun simctl boot x'\nE",
            "ssh mac 'bash -s x' <<'E'\nxcrun simctl boot $1\nE",
            "ssh mac -- xcrun simctl boot x",
            "ssh mac 'caffeinate -t 60 xcrun simctl boot x'",
            "ssh mac 'S=\"xcrun simctl\"; $S boot x'",
        ] {
            let refusal = told(command, Shell::Bash, true);
            assert_eq!(refusal.as_deref(), Some(BY_HAND), "{command}");
            assert_eq!(told(command, Shell::Bash, false), None, "{command}");
        }
    }

    #[test]
    fn other_work_on_the_mac_goes_on() {
        for command in [
            "ssh mac xcrun simctl list devices booted",
            "ssh mac 'xcrun simctl install booted a.app && xcrun simctl launch booted com.a.b'",
            "ssh mac xcrun simctl shutdown E1A5",
            "ssh mac 'emulator -list-avds; sdkmanager --list'",
            "ssh mac 'pgrep -x Simulator; pkill -x Simulator; rm -rf /tmp/a'",
            "ssh mac 'echo open -a Simulator'",
            "ssh mac \"osascript -e 'quit app \\\"Simulator\\\"'\"",
            "ssh mac \"osascript -e 'tell application \\\"System Events\\\" to (name of processes) contains \\\"Simulator\\\"'\"",
            "ssh mac 'open ~/a/SimulatorShots/x.png'",
            "ssh mac 'qemu-system-aarch64 -M virt -kernel k'",
            "ssh mac 'cat > a.txt' <<'E' | tail -1\nemulator -avd x\nE",
            "ssh mac uname; cat <<'E' | tail -1\nemulator -avd x\nE",
            "ssh mac 'cat > notes.txt' <<E\nemulator -avd x\nE",
            "ssh mac 'cd app && scripts/shots.sh'",
            "ssh other emulator -avd x",
            "python scripts/mac.py sim",
            "emulator -avd Pixel_9",
            "flutter emulators --launch Pixel_9",
            "grep -rn 'ssh mac emulator' docs",
        ] {
            assert_eq!(told(command, Shell::Bash, true), None, "{command}");
        }
    }
}
