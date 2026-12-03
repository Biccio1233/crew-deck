//! Servizio PTY: più sessioni di shell, ognuna con il suo processo, la sua cartella e il suo stato.
//! Nato dalla prova tecnica «Scrittoio» (02/12/2026); più sessioni dal passo 1 del terminale (03/12/2026).
//! Il processo si termina solo con `kill`/`kill_tutte`: il `Drop` non uccide nulla.
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

pub struct SessionConfig {
    pub working_directory: PathBuf,
}

pub enum Event {
    Output(Vec<u8>),
    Exit(u32),
    Error(String),
}

/// Restituire `false` stacca l'ascoltatore; la shell continua.
pub type Ascoltatore = Box<dyn FnMut(&Event) -> bool + Send>;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "tipo", content = "valore")]
pub enum Stato {
    InEsecuzione,
    Terminata(u32),
    Disconnessa(String),
}

#[derive(Clone, Debug, Serialize)]
pub struct Info {
    pub id: u64,
    pub cartella: PathBuf,
    pub stato: Stato,
}

type Killer = Arc<Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>>;

struct Sessione {
    master: Box<dyn MasterPty + Send>,
    input: Box<dyn Write + Send>,
    killer: Killer,
    cartella: PathBuf,
    stato: Arc<Mutex<Stato>>,
    ascoltatori: Arc<Mutex<Vec<Ascoltatore>>>,
}

#[derive(Default)]
pub struct PtyService {
    sessioni: Mutex<HashMap<u64, Sessione>>,
    prossimo: AtomicU64,
}

fn blocca<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // Un thread andato in panico non deve bloccare tutte le sessioni.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn manca(id: u64) -> io::Error {
    io::Error::other(format!("Sessione {id} chiusa."))
}

impl PtyService {
    pub fn create(&self, config: SessionConfig, cols: u16, rows: u16) -> Result<u64, Box<dyn std::error::Error>> {
        let pair = native_pty_system().openpty(size(cols, rows))?;
        let shell = std::env::var_os("SHELL")
            .map(PathBuf::from)
            .filter(|c| c.file_name().is_some_and(|n| n == "zsh"))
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

        let id = self.prossimo.fetch_add(1, Ordering::Relaxed) + 1;
        let killer: Killer = Arc::new(Mutex::new(Some(child.clone_killer())));
        let stato = Arc::new(Mutex::new(Stato::InEsecuzione));
        let ascoltatori: Arc<Mutex<Vec<Ascoltatore>>> = Arc::default();
        blocca(&self.sessioni).insert(id, Sessione {
            master: pair.master,
            input,
            killer: killer.clone(),
            cartella: config.working_directory,
            stato: stato.clone(),
            ascoltatori: ascoltatori.clone(),
        });

        std::thread::spawn(move || {
            let pubblica = |evento: Event| blocca(&ascoltatori).retain_mut(|a| a(&evento));
            let mut bytes = [0; 8192];
            loop {
                match reader.read(&mut bytes) {
                    Ok(0) => break,
                    Ok(n) => pubblica(Event::Output(bytes[..n].to_vec())),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    // Su macOS la lettura dà EIO quando la shell esce: decide l'esito del processo.
                    Err(_) => break,
                }
            }
            let fine = match child.wait() {
                Ok(s) => { *blocca(&stato) = Stato::Terminata(s.exit_code()); Event::Exit(s.exit_code()) }
                Err(e) => { *blocca(&stato) = Stato::Disconnessa(e.to_string()); Event::Error(e.to_string()) }
            };
            blocca(&killer).take();
            pubblica(fine);
        });
        Ok(id)
    }

    /// Aggiunge un ascoltatore a una sessione viva. ponytail: chi si abbona dopo non riceve l'output passato
    /// (i terminali dell'interfaccia restano montati); con il processo in background servirà un buffer circolare.
    pub fn subscribe(&self, id: u64, ascoltatore: impl FnMut(&Event) -> bool + Send + 'static) -> io::Result<()> {
        let sessioni = blocca(&self.sessioni);
        let s = sessioni.get(&id).ok_or_else(|| manca(id))?;
        blocca(&s.ascoltatori).push(Box::new(ascoltatore));
        Ok(())
    }

    pub fn write(&self, id: u64, bytes: &[u8]) -> io::Result<()> {
        let mut sessioni = blocca(&self.sessioni);
        let s = sessioni.get_mut(&id).ok_or_else(|| manca(id))?;
        s.input.write_all(bytes)?;
        s.input.flush()
    }

    pub fn resize(&self, id: u64, cols: u16, rows: u16) -> Result<(), Box<dyn std::error::Error>> {
        let sessioni = blocca(&self.sessioni);
        let s = sessioni.get(&id).ok_or_else(|| manca(id))?;
        s.master.resize(size(cols, rows))?;
        Ok(())
    }

    /// Termina il processo (se vivo) e toglie la sessione.
    pub fn kill(&self, id: u64) {
        let tolta = blocca(&self.sessioni).remove(&id);
        if let Some(s) = tolta {
            if let Some(mut k) = blocca(&s.killer).take() {
                let _ = k.kill();
            }
        }
    }

    /// Solo alla chiusura esplicita dell'app.
    pub fn kill_tutte(&self) {
        let ids: Vec<u64> = blocca(&self.sessioni).keys().copied().collect();
        for id in ids {
            self.kill(id);
        }
    }

    pub fn vive(&self) -> usize {
        self.elenco().iter().filter(|i| i.stato == Stato::InEsecuzione).count()
    }

    pub fn elenco(&self) -> Vec<Info> {
        let mut v: Vec<Info> = blocca(&self.sessioni)
            .iter()
            .map(|(id, s)| Info { id: *id, cartella: s.cartella.clone(), stato: blocca(&s.stato).clone() })
            .collect();
        v.sort_by_key(|i| i.id);
        v
    }
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize { cols: cols.max(2), rows: rows.max(2), pixel_width: 0, pixel_height: 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::mpsc, time::{Duration, Instant}};

    fn copia(e: &Event) -> Event {
        match e {
            Event::Output(b) => Event::Output(b.clone()),
            Event::Exit(c) => Event::Exit(*c),
            Event::Error(m) => Event::Error(m.clone()),
        }
    }

    fn apri(t: &PtyService, dir: &std::path::Path) -> (u64, mpsc::Receiver<Event>) {
        let id = t.create(SessionConfig { working_directory: dir.to_path_buf() }, 80, 24).unwrap();
        let (tx, rx) = mpsc::channel();
        t.subscribe(id, move |e: &Event| tx.send(copia(e)).is_ok()).unwrap();
        (id, rx)
    }

    fn aspetta(rx: &mpsc::Receiver<Event>, cosa: &[u8], buf: &mut Vec<u8>) {
        let limite = Instant::now() + Duration::from_secs(10);
        // Si cerca solo nella parte nuova (più la coda che può contenere l'inizio di `cosa`).
        let mut da = 0;
        while !buf[da..].windows(cosa.len()).any(|p| p == cosa) {
            da = buf.len().saturating_sub(cosa.len());
            match rx.recv_timeout(limite.saturating_duration_since(Instant::now())) {
                Ok(Event::Output(b)) => buf.extend(b),
                Ok(Event::Exit(c)) => panic!("shell terminata con codice {c}"),
                Ok(Event::Error(e)) => panic!("{e}"),
                Err(e) => panic!("in attesa di {:?}: {e}; output: {:?}", String::from_utf8_lossy(cosa), String::from_utf8_lossy(buf)),
            }
        }
    }

    #[test]
    fn shell_uses_session_directory_handles_color_resize_and_interrupt() {
        let project = tempfile::tempdir().unwrap();
        let directory = project.path().join("session");
        fs::create_dir(&directory).unwrap();
        let directory = directory.canonicalize().unwrap();
        let t = PtyService::default();
        let (id, rx) = apri(&t, &directory);
        let mut buf = Vec::new();
        t.write(id, b"echo PTY_READY:$PWD; printf '\\033[31mCOLOR\\033[0m\\n'\r").unwrap();
        aspetta(&rx, format!("PTY_READY:{}\r\n", directory.display()).as_bytes(), &mut buf);
        aspetta(&rx, b"\x1b[31mCOLOR\x1b[0m", &mut buf);
        t.write(id, b"stty size; /usr/bin/python3 -u -c 'import signal; signal.signal(signal.SIGWINCH, lambda *_: print(\"RECEIVED_WINCH\")); print(\"TRAP_READY\"); signal.pause()'\r").unwrap();
        aspetta(&rx, b"24 80\r\n", &mut buf);
        aspetta(&rx, b"\r\nTRAP_READY\r\n", &mut buf);
        t.resize(id, 101, 33).unwrap();
        aspetta(&rx, b"\r\nRECEIVED_WINCH\r\n", &mut buf);
        t.write(id, b"\x03").unwrap();
        t.write(id, b"echo INTERRUPTED:$?; stty size\r").unwrap();
        aspetta(&rx, b"INTERRUPTED:130\r\n", &mut buf);
        aspetta(&rx, b"33 101\r\n", &mut buf);
        t.write(id, b"exit 7\r").unwrap();
        loop {
            match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                Event::Output(_) => continue,
                Event::Exit(c) => { assert_eq!(c, 7); break; }
                Event::Error(e) => panic!("{e}"),
            }
        }
        assert_eq!(t.elenco()[0].stato, Stato::Terminata(7));
        assert_eq!(t.vive(), 0);
    }

    #[test]
    fn two_sessions_are_independent_and_kill_touches_only_one() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let t = PtyService::default();
        let (ia, ra) = apri(&t, a.path());
        let (ib, rb) = apri(&t, b.path());
        assert_ne!(ia, ib);
        assert_eq!(t.vive(), 2);
        let (mut ba, mut bb) = (Vec::new(), Vec::new());
        t.write(ia, b"cd /tmp && echo A_IN:$PWD\r").unwrap();
        t.write(ib, b"echo B_IN:$PWD\r").unwrap();
        aspetta(&ra, b"A_IN:/tmp", &mut ba);
        aspetta(&rb, format!("B_IN:{}", b.path().canonicalize().unwrap().display()).as_bytes(), &mut bb);
        t.kill(ia);
        assert!(t.write(ia, b"pwd\r").is_err());
        t.write(ib, b"echo B_ANCORA\r").unwrap();
        aspetta(&rb, b"B_ANCORA", &mut bb);
        assert_eq!(t.elenco().iter().map(|i| i.id).collect::<Vec<_>>(), vec![ib]);
        t.kill_tutte();
        assert!(t.elenco().is_empty());
    }

    #[test]
    fn losing_and_regaining_a_subscriber_keeps_the_shell_alive() {
        let dir = tempfile::tempdir().unwrap();
        let t = PtyService::default();
        let id = t.create(SessionConfig { working_directory: dir.path().to_path_buf() }, 80, 24).unwrap();
        let (tx, rx) = mpsc::channel();
        t.subscribe(id, move |_: &Event| { let _ = tx.send(()); false }).unwrap();
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        // Nessuno ascolta: la shell deve comunque eseguire.
        t.write(id, b"echo vivo > prova\r").unwrap();
        let prova = dir.path().join("prova");
        let limite = Instant::now() + Duration::from_secs(10);
        while !prova.exists() && Instant::now() < limite { std::thread::sleep(Duration::from_millis(20)); }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(fs::read_to_string(&prova).unwrap(), "vivo\n");
        // Ci si riabbona alla stessa sessione.
        let (tx2, rx2) = mpsc::channel();
        t.subscribe(id, move |e: &Event| tx2.send(copia(e)).is_ok()).unwrap();
        t.write(id, b"echo DI_NUOVO\r").unwrap();
        aspetta(&rx2, b"DI_NUOVO\r\n", &mut Vec::new());
        t.kill(id);
    }

    #[test]
    fn fast_output_arrives_complete() {
        let dir = tempfile::tempdir().unwrap();
        let t = PtyService::default();
        let (id, rx) = apri(&t, dir.path());
        let mut buf = Vec::new();
        // Il segnale di fine lo calcola la shell: nell'eco del comando digitato non compare.
        t.write(id, b"yes | head -100000; echo FINE_$((40+2))\r").unwrap();
        aspetta(&rx, b"FINE_42\r\n", &mut buf);
        let righe = buf.windows(3).filter(|p| p == b"y\r\n").count();
        assert_eq!(righe, 100_000);
        t.kill(id);
    }
}
