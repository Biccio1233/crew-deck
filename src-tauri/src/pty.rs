//! Servizio PTY: crea, scrive, ridimensiona e termina la shell della sessione; l'output va agli abbonati.
//! Portato da Scrittoio (prova tecnica del 02/12/2026). Per ora una sola sessione: la Fase 1 lo porta a più sessioni.
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use std::{
    io::{self, Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
};

pub struct SessionConfig {
    pub working_directory: PathBuf,
}

pub enum Event {
    Output(Vec<u8>),
    Exit(u32),
    Error(String),
}

pub struct Subscription(Box<dyn FnMut(Event) -> bool + Send>);

type ProcessKiller = Arc<Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>>;

struct Session {
    master: Box<dyn MasterPty + Send>,
    input: Box<dyn Write + Send>,
    killer: ProcessKiller,
    _config: SessionConfig,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(mut killer) = self.killer.lock().unwrap().take() {
            let _ = killer.kill();
        }
    }
}

#[derive(Default)]
pub struct PtyService {
    session: Mutex<Option<Session>>,
}

impl PtyService {
    /// Returning false detaches the subscriber while the service continues draining output.
    pub fn subscribe(listener: impl FnMut(Event) -> bool + Send + 'static) -> Subscription {
        Subscription(Box::new(listener))
    }

    pub fn create(
        &self,
        config: SessionConfig,
        cols: u16,
        rows: u16,
        mut subscriber: Option<Subscription>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut slot = self.session.lock().unwrap();
        let pair = native_pty_system().openpty(size(cols, rows))?;
        let shell = std::env::var_os("SHELL")
            .map(PathBuf::from)
            .filter(|candidate| candidate.file_name().is_some_and(|name| name == "zsh"))
            .unwrap_or_else(|| PathBuf::from("/bin/zsh"));
        let mut command = CommandBuilder::new(shell);
        command.cwd(&config.working_directory);
        command.args(["-l", "-i"]);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");

        let mut reader = pair.master.try_clone_reader()?;
        let input = pair.master.take_writer()?;
        let mut child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let killer = Arc::new(Mutex::new(Some(child.clone_killer())));
        *slot = Some(Session {
            master: pair.master,
            input,
            killer: killer.clone(),
            _config: config,
        });
        std::thread::spawn(move || {
            let mut publish = |event| {
                if subscriber.as_mut().is_some_and(|listener| !listener.0(event)) {
                    subscriber = None;
                }
            };
            let mut bytes = [0; 8192];
            loop {
                match reader.read(&mut bytes) {
                    Ok(0) => break,
                    Ok(count) => publish(Event::Output(bytes[..count].to_vec())),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => {
                        publish(Event::Error(error.to_string()));
                        break;
                    }
                }
            }
            let status = child.wait();
            killer.lock().unwrap().take();
            match status {
                Ok(status) => publish(Event::Exit(status.exit_code())),
                Err(error) => publish(Event::Error(error.to_string())),
            }
        });
        Ok(())
    }

    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let mut slot = self.session.lock().unwrap();
        let session = slot.as_mut().ok_or_else(|| io::Error::other("Sessione chiusa."))?;
        session.input.write_all(bytes)?;
        session.input.flush()
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(session) = self.session.lock().unwrap().as_ref() {
            session.master.resize(size(cols, rows))?;
        }
        Ok(())
    }

    pub fn kill(&self) {
        self.session.lock().unwrap().take();
    }
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols: cols.max(2),
        rows: rows.max(2),
        pixel_width: 0,
        pixel_height: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::mpsc, time::{Duration, Instant}};

    #[test]
    fn shell_uses_session_directory_handles_color_resize_and_interrupt() {
        let project = tempfile::tempdir().unwrap();
        let directory = project.path().join("session");
        fs::create_dir(&directory).unwrap();
        let directory = directory.canonicalize().unwrap();
        let terminal = PtyService::default();
        let (send, receive) = mpsc::channel();
        terminal.create(
            SessionConfig { working_directory: directory.clone() },
            80,
            24,
            Some(PtyService::subscribe(move |event| send.send(event).is_ok())),
        ).unwrap();

        let mut transcript = Vec::new();
        let mut expect = |line: &[u8]| {
            let deadline = Instant::now() + Duration::from_secs(8);
            while !transcript.windows(line.len()).any(|part| part == line) {
                let left = deadline.saturating_duration_since(Instant::now());
                match receive.recv_timeout(left) {
                    Ok(Event::Output(bytes)) => transcript.extend(bytes),
                    Ok(Event::Error(error)) => panic!("{error}"),
                    Ok(Event::Exit(code)) => panic!("Shell terminata con codice {code}"),
                    Err(error) => panic!("In attesa di {:?}: {error}. Output: {:?}", String::from_utf8_lossy(line), String::from_utf8_lossy(&transcript)),
                }
            }
        };
        terminal.write(b"echo PTY_READY:$PWD; printf '\\033[31mCOLOR\\033[0m\\n'; ls -la\r").unwrap();
        expect(format!("PTY_READY:{}\r\n", directory.display()).as_bytes());
        expect(b"\x1b[31mCOLOR\x1b[0m");
        terminal.write(b"stty size; /usr/bin/python3 -u -c 'import signal; signal.signal(signal.SIGWINCH, lambda *_: print(\"RECEIVED_WINCH\")); print(\"TRAP_READY\"); signal.pause()'\r").unwrap();
        expect(b"24 80\r\n");
        expect(b"\r\nTRAP_READY\r\n");
        terminal.resize(101, 33).unwrap();
        expect(b"\r\nRECEIVED_WINCH\r\n");
        terminal.write(b"\x03").unwrap();
        expect(b"^C\r\n");
        terminal.write(b"echo INTERRUPTED:$?; stty size; scrittoio_comando_inesistente\r").unwrap();
        expect(b"INTERRUPTED:130\r\n");
        expect(b"33 101\r\n");
        expect(b"command not found: scrittoio_comando_inesistente");
        terminal.write(b"exit 7\r").unwrap();
        loop {
            match receive.recv_timeout(Duration::from_secs(8)).unwrap() {
                Event::Output(_) => continue,
                Event::Exit(code) => { assert_eq!(code, 7); break; }
                Event::Error(error) => panic!("{error}"),
            }
        }
    }

    #[test]
    fn losing_the_output_subscriber_does_not_stop_the_shell() {
        let directory = tempfile::tempdir().unwrap();
        let proof = directory.path().join("proof");
        let (send, receive) = mpsc::channel();
        let terminal = PtyService::default();
        terminal.create(
            SessionConfig { working_directory: directory.path().to_path_buf() },
            80,
            24,
            Some(PtyService::subscribe(move |_| {
                let _ = send.send(());
                false
            })),
        ).unwrap();
        receive.recv_timeout(Duration::from_secs(8)).unwrap();
        terminal.write(b"echo alive > proof\r").unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !proof.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(fs::read_to_string(proof).unwrap(), "alive\n");
        terminal.kill();
        assert!(terminal.write(b"pwd\r").is_err());
    }
}
