//! Shell local dans un pseudo-terminal.
use crate::{End, Error, Input, Inputs, Screen, Services};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::{
    io::{Read, Write},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

/// Programme et arguments pour `command`. PowerShell par défaut ; il reste ouvert après la commande.
#[cfg(any(windows, test))]
fn windows(command: &str) -> Vec<String> {
    let list = |l: &[&str]| l.iter().map(|a| a.to_string()).collect();
    match command {
        "" | "PowerShell" => list(&["powershell.exe", "-NoLogo"]),
        "cmd.exe" | "Invite de commandes" => list(&["cmd.exe"]),
        "wsl.exe" => list(&["wsl.exe", "--cd", "~"]),
        // Encodée : aucune règle de guillemets entre la ligne de commande et PowerShell.
        _ => {
            use russh::keys::ssh_key::encoding::base64::{Base64, Encoding};
            let bytes: Vec<u8> = command.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let code = Base64::encode_string(&bytes);
            list(&[
                "powershell.exe",
                "-NoLogo",
                "-NoExit",
                "-EncodedCommand",
                &code,
            ])
        }
    }
}

/// `command` vide : shell de connexion.
pub fn open(
    command: &str,
    folder: &Path,
    screen: Arc<dyn Screen>,
    mut input: Inputs,
) -> Result<(), Error> {
    let size = |cols, rows| PtySize {
        rows,
        cols,
        ..Default::default()
    };
    let pair = native_pty_system().openpty(size(80, 24))?;
    #[cfg(unix)]
    let mut program = {
        let mut program = CommandBuilder::new_default_prog();
        if !command.is_empty() {
            let shell = program.get_shell();
            program = CommandBuilder::new(&shell);
            program.args(["-c", &format!("{command}; exec \"{shell}\" -l")]);
        }
        program
    };
    #[cfg(windows)]
    let mut program = {
        let args = windows(command);
        let mut program = CommandBuilder::new(&args[0]);
        program.args(&args[1..]);
        program
    };
    program.env("TERM", "xterm-256color");
    program.env("COLORTERM", "truecolor");
    program.env("TERM_PROGRAM", "Passerelle");
    program.env("LANG", crate::lang());
    program.cwd(folder);
    let mut child = pair.slave.spawn_command(program)?;
    drop(pair.slave);
    let (mut reader, mut writer) = (pair.master.try_clone_reader()?, pair.master.take_writer()?);
    let (master, mut killer) = (pair.master, child.clone_killer());
    let begin = Instant::now();
    screen.connected(Services::default());
    std::thread::spawn(move || {
        while let Some(message) = input.blocking_recv() {
            let _ = match message {
                Input::Bytes(data) => writer.write_all(&data).map_err(Into::into),
                Input::Size(cols, rows) => master.resize(size(cols, rows)),
            };
        }
        let _ = killer.kill();
    });
    std::thread::spawn(move || {
        let mut buffer = vec![0; 1 << 16];
        while let Ok(n @ 1..) = reader.read(&mut buffer) {
            screen.output(&buffer[..n]);
        }
        screen.ended(match child.wait() {
            // Fini aussitôt : le shell n'a pas pu démarrer, son message doit rester lisible.
            Ok(s) if s.signal().is_none() && begin.elapsed() > Duration::from_secs(1) => {
                End::Exited
            }
            Ok(s) => End::Lost(s.to_string()),
            Err(e) => End::Lost(e.to_string()),
        });
    });
    Ok(())
}

/// Commande `mosh`, le programme du système. mosh découpe « --ssh » comme le ferait un shell.
pub fn mosh(s: &coeur::Session) -> String {
    use crate::sftp::quote;
    let mut ssh = vec!["ssh".into(), "-p".into(), s.port.unwrap_or(22).to_string()];
    if !s.key_path.is_empty() {
        ssh.extend(["-i".into(), s.key_path.clone()]);
    }
    let ssh: Vec<_> = ssh.iter().map(|a| quote(a)).collect();
    // mosh-server refuse de démarrer sans UTF-8 : à défaut de la langue du serveur, C.UTF-8 s'il existe.
    let script = format!(
        "u() {{ [ \"$(locale charmap 2>/dev/null)\" = UTF-8 ]; }}; u || (export LC_ALL={0}; u) || \
         {{ locale -a 2>/dev/null | grep -qi '^c[.]utf-*8$' && export LC_ALL=C.UTF-8; }}; exec mosh-server \"$@\"",
        quote(&crate::lang())
    );
    let place = if s.user.is_empty() {
        s.host.clone()
    } else {
        format!("{}@{}", s.user, s.host)
    };
    let mut all = vec![
        "mosh".into(),
        format!("--ssh={}", ssh.join(" ")),
        format!("--server=sh -c {} mosh", quote(&script)),
        "--".into(),
        place,
    ];
    if !s.command.is_empty() {
        all.extend(["sh".into(), "-c".into(), s.command.clone()]);
    }
    let all: Vec<_> = all.iter().map(|a| quote(a)).collect();
    // Une application lancée depuis le Finder ne voit pas les programmes de Homebrew.
    format!(
        "PATH=\"$PATH:/opt/homebrew/bin:/usr/local/bin\" {}",
        all.join(" ")
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_commands_are_encoded() {
        assert_eq!(
            super::windows("dir \"é\"").last().unwrap(),
            "ZABpAHIAIAAiAOkAIgA="
        );
        assert_eq!(super::windows("cmd.exe"), ["cmd.exe"]);
    }
}
