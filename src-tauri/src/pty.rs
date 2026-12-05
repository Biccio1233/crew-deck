//! Servizio PTY: più sessioni di shell, ognuna con il suo processo, la sua cartella e il suo stato.
//! Nato dalla prova tecnica «Scrittoio» (02/12/2026); più sessioni dal passo 1 del terminale (03/12/2026).
//! Il processo si termina solo con `kill`/`kill_tutte` (SIGHUP, poi SIGKILL a chi resta).
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};

/// Dopo il SIGHUP, quanto si aspetta prima del SIGKILL.
const GRAZIA: Duration = Duration::from_secs(2);

pub struct SessionConfig {
    pub working_directory: PathBuf,
    /// Segno segreto della scheda: la shell lo mette nei suoi marcatori, così l'output di un programma
    /// o di un server remoto non può fingersi il prompt.
    pub segno: String,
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
    /// terminale della scheda (es. «/dev/ttys012»): collega un agente della Plancia alla sua scheda
    pub tty: Option<String>,
}

struct Sessione {
    master: Box<dyn MasterPty + Send>,
    // I byte vanno a un thread di scrittura: se il programma non legge, si ferma quel thread, non l'app.
    // ponytail: la coda non ha limite; un programma che non legge mai la fa crescere finché la scheda resta aperta.
    input: mpsc::Sender<Vec<u8>>,
    shell: Option<u32>,
    tty: Option<String>,
    // vera appena `wait` ritorna: da lì il PID della shell può essere riusato e non si segnala più
    morta: Arc<AtomicBool>,
    cartella: PathBuf,
    stato: Arc<Mutex<Stato>>,
    ascoltatori: Arc<Mutex<Vec<Ascoltatore>>>,
}

/// Chi va forzato con SIGKILL se ignora il SIGHUP.
struct Fine {
    gruppo: Option<libc::pid_t>,
    shell: Option<libc::pid_t>,
    morta: Arc<AtomicBool>,
}

impl Fine {
    fn shell_viva(&self) -> bool {
        !self.morta.load(Ordering::SeqCst)
    }

    fn forza(self) {
        // ponytail: il gruppo non si può riconoscere con certezza (macOS non ha pidfd); il suo numero torna
        // libero solo quando tutti i suoi processi sono finiti, e in 2 s il riuso è praticamente impossibile.
        unsafe {
            if let Some(g) = self.gruppo.filter(|g| Some(*g) != self.shell) { libc::killpg(g, libc::SIGKILL); }
            if let (Some(p), true) = (self.shell, self.shell_viva()) { libc::kill(p, libc::SIGKILL); }
        }
    }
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
    /// `primo` crea l'ascoltatore iniziale (riceve l'id): è registrato prima che parta la lettura, così non si perde il primo output.
    pub fn create(&self, config: SessionConfig, cols: u16, rows: u16, primo: impl FnOnce(u64) -> Ascoltatore) -> Result<u64, Box<dyn std::error::Error>> {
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
        if let Some(dir) = crate::integrazione::zdotdir() {
            match std::env::var_os("ZDOTDIR") {
                Some(utente) => command.env("CREWDECK_ZDOTDIR", utente),
                None => command.env_remove("CREWDECK_ZDOTDIR"),
            }
            command.env("ZDOTDIR", dir);
            command.env("CREWDECK_TMP", dir);
            command.env("CREWDECK_SEGNO", &config.segno);
        }

        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        let mut child = pair.slave.spawn_command(command)?;
        drop(pair.slave);

        let tty = pair.master.tty_name().map(|p| p.to_string_lossy().into_owned());
        let id = self.prossimo.fetch_add(1, Ordering::Relaxed) + 1;
        let shell = child.process_id();
        let stato = Arc::new(Mutex::new(Stato::InEsecuzione));
        let morta = Arc::new(AtomicBool::new(false));
        let ascoltatori: Arc<Mutex<Vec<Ascoltatore>>> = Arc::new(Mutex::new(vec![primo(id)]));
        let (input, coda) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            // finisce quando la sessione viene tolta (canale chiuso) o il PTY non accetta più byte
            for bytes in coda {
                if writer.write_all(&bytes).and_then(|_| writer.flush()).is_err() {
                    break;
                }
            }
        });
        blocca(&self.sessioni).insert(id, Sessione {
            master: pair.master,
            input,
            shell,
            tty,
            morta: morta.clone(),
            cartella: config.working_directory,
            stato: stato.clone(),
            ascoltatori: ascoltatori.clone(),
        });

        let (letto, fine_lettura) = mpsc::channel::<()>();
        let in_lettura = ascoltatori.clone();
        std::thread::spawn(move || {
            let mut bytes = [0; 8192];
            loop {
                match reader.read(&mut bytes) {
                    Ok(0) => break,
                    Ok(n) => { let e = Event::Output(bytes[..n].to_vec()); blocca(&in_lettura).retain_mut(|a| a(&e)); }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    // Su macOS la lettura dà EIO quando l'ultimo processo chiude il terminale.
                    Err(_) => break,
                }
            }
            let _ = letto.send(());
        });
        // L'attesa della shell non dipende dalla fine dell'output: un processo rimasto in background
        // può tenere aperto il terminale, ma la scheda deve risultare chiusa quando la shell esce.
        std::thread::spawn(move || {
            let esito = child.wait();
            morta.store(true, Ordering::SeqCst);
            // si lascia arrivare l'ultimo output prima dell'avviso di fine
            let _ = fine_lettura.recv_timeout(Duration::from_millis(300));
            let fine = match esito {
                Ok(s) => { *blocca(&stato) = Stato::Terminata(s.exit_code()); Event::Exit(s.exit_code()) }
                Err(e) => { *blocca(&stato) = Stato::Disconnessa(e.to_string()); Event::Error(e.to_string()) }
            };
            blocca(&ascoltatori).retain_mut(|a| a(&fine));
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

    /// Accoda i byte per la shell e torna subito, anche se il programma in primo piano non legge.
    pub fn write(&self, id: u64, bytes: &[u8]) -> io::Result<()> {
        let sessioni = blocca(&self.sessioni);
        let s = sessioni.get(&id).ok_or_else(|| manca(id))?;
        s.input.send(bytes.to_vec()).map_err(|_| manca(id))
    }

    pub fn resize(&self, id: u64, cols: u16, rows: u16) -> Result<(), Box<dyn std::error::Error>> {
        let sessioni = blocca(&self.sessioni);
        let s = sessioni.get(&id).ok_or_else(|| manca(id))?;
        s.master.resize(size(cols, rows))?;
        Ok(())
    }

    /// Termina la sessione: SIGHUP alla shell e al gruppo in primo piano, SIGKILL dopo la grazia
    /// a chi è ancora vivo. Torna subito; la sessione esce dall'elenco.
    pub fn kill(&self, id: u64) {
        if let Some(f) = self.termina(id) {
            std::thread::spawn(move || { std::thread::sleep(GRAZIA); f.forza(); });
        }
    }

    /// Solo alla chiusura esplicita dell'app. Aspetta (al massimo la grazia) e forza prima di tornare:
    /// dopo, l'app esce e un thread non farebbe in tempo.
    pub fn kill_tutte(&self) {
        let ids: Vec<u64> = blocca(&self.sessioni).keys().copied().collect();
        let fini: Vec<Fine> = ids.into_iter().filter_map(|id| self.termina(id)).collect();
        let limite = std::time::Instant::now() + GRAZIA;
        while fini.iter().any(Fine::shell_viva) && std::time::Instant::now() < limite {
            std::thread::sleep(Duration::from_millis(50));
        }
        for f in fini { f.forza(); }
    }

    /// Toglie la sessione e manda SIGHUP; restituisce ciò che serve per il SIGKILL, se resta qualcuno da forzare.
    fn termina(&self, id: u64) -> Option<Fine> {
        let s = blocca(&self.sessioni).remove(&id)?;
        let gruppo = s.master.process_group_leader().filter(|g| *g > 1);
        let shell = s.shell.map(|p| p as libc::pid_t).filter(|p| *p > 1);
        let morta = s.morta.clone();
        // chiudere il master toglie il terminale a tutti i processi della scheda (il sistema manda SIGHUP
        // al gruppo in primo piano): con la shell già finita non si segnala nulla a mano, il PID può essere riusato
        drop(s);
        if morta.load(Ordering::SeqCst) {
            return None;
        }
        // gruppo: il comando in primo piano (top, una CLI); shell: zsh, che inoltra ai suoi job
        unsafe {
            if let Some(g) = gruppo.filter(|g| Some(*g) != shell) { libc::killpg(g, libc::SIGHUP); }
            if let Some(p) = shell { libc::kill(p, libc::SIGHUP); }
        }
        Some(Fine { gruppo, shell, morta })
    }

    /// Gruppo del programma in primo piano, se non è la shell (ssh, claude, top…): serve all'etichetta della scheda.
    pub fn primo_piano(&self, id: u64) -> Option<libc::pid_t> {
        let sessioni = blocca(&self.sessioni);
        let s = sessioni.get(&id)?;
        let g = s.master.process_group_leader().filter(|g| *g > 1)?;
        (Some(g as u32) != s.shell).then_some(g)
    }

    pub fn vive(&self) -> usize {
        self.elenco().iter().filter(|i| i.stato == Stato::InEsecuzione).count()
    }

    pub fn elenco(&self) -> Vec<Info> {
        let mut v: Vec<Info> = blocca(&self.sessioni)
            .iter()
            .map(|(id, s)| Info { id: *id, cartella: s.cartella.clone(), stato: blocca(&s.stato).clone(), tty: s.tty.clone() })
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
        let (tx, rx) = mpsc::channel();
        let id = t.create(SessionConfig { working_directory: dir.to_path_buf(), segno: "prova".into() }, 80, 24, |_| Box::new(move |e: &Event| tx.send(copia(e)).is_ok())).unwrap();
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
        let (tx, rx) = mpsc::channel();
        let id = t.create(SessionConfig { working_directory: dir.path().to_path_buf(), segno: "prova".into() }, 80, 24, |_| Box::new(move |_: &Event| { let _ = tx.send(()); false })).unwrap();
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

    fn aspetta_fine(rx: &mpsc::Receiver<Event>, entro: Duration) -> Option<u32> {
        let limite = Instant::now() + entro;
        while let Ok(e) = rx.recv_timeout(limite.saturating_duration_since(Instant::now())) {
            match e { Event::Exit(c) => return Some(c), Event::Error(m) => panic!("{m}"), Event::Output(_) => {} }
        }
        None
    }

    #[test]
    fn a_program_that_does_not_read_input_does_not_block_the_service() {
        let dir = tempfile::tempdir().unwrap();
        let t = PtyService::default();
        let (id, rx) = apri(&t, dir.path());
        let mut buf = Vec::new();
        t.write(id, b"/usr/bin/python3 -c 'import tty,time; tty.setraw(0); print(\"RAW_PRONTO\", flush=True); time.sleep(30)'\r").unwrap();
        aspetta(&rx, b"RAW_PRONTO", &mut buf);
        // oltre la coda del PTY (circa 1 KB su macOS): prima si bloccava col lock di tutte le sessioni preso
        let inizio = Instant::now();
        t.write(id, &vec![b'x'; 64 * 1024]).unwrap();
        assert_eq!(t.vive(), 1);
        t.kill(id);
        assert!(inizio.elapsed() < Duration::from_millis(500), "{:?}", inizio.elapsed());
        assert!(t.elenco().is_empty());
    }

    #[test]
    fn kill_ends_a_foreground_program_that_ignores_sighup() {
        let dir = tempfile::tempdir().unwrap();
        let t = PtyService::default();
        let (id, rx) = apri(&t, dir.path());
        let mut buf = Vec::new();
        let pidfile = dir.path().join("pid");
        t.write(id, format!("/usr/bin/python3 -c 'import os,signal,time; signal.signal(signal.SIGHUP, signal.SIG_IGN); open(\"{}\",\"w\").write(str(os.getpid())); print(\"OSTINATO\", flush=True); time.sleep(60)'\r", pidfile.display()).as_bytes()).unwrap();
        aspetta(&rx, b"OSTINATO\r\n", &mut buf);
        let pid: i32 = fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
        t.kill(id);
        let limite = Instant::now() + GRAZIA + Duration::from_secs(3);
        while unsafe { libc::kill(pid, 0) } == 0 && Instant::now() < limite { std::thread::sleep(Duration::from_millis(50)); }
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "il programma che ignora SIGHUP è ancora vivo");
    }

    #[test]
    fn the_shell_reports_prompt_folder_and_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        let vera = dir.path().canonicalize().unwrap();
        let t = PtyService::default();
        let (id, rx) = apri(&t, &vera);
        let mut buf = Vec::new();
        aspetta(&rx, b"\x1b]133;A;0;prova\x07", &mut buf);
        let testo = String::from_utf8_lossy(&buf).into_owned();
        assert!(testo.contains(&format!("{}\x07", vera.display())), "manca la cartella (OSC 7): {testo:?}");
        buf.clear();
        t.write(id, b"false\r").unwrap();
        aspetta(&rx, b"\x1b]133;C;prova\x07", &mut buf);
        aspetta(&rx, b"\x1b]133;D;1;prova\x07", &mut buf);
        // alla fine la shell ha di nuovo lo ZDOTDIR dell'utente, non quello temporaneo
        buf.clear();
        t.write(id, b"echo zd=${ZDOTDIR:-vuoto} tmp=${CREWDECK_TMP:-vuoto}.\r").unwrap();
        aspetta(&rx, b"tmp=vuoto.\r\n", &mut buf);
        assert!(!String::from_utf8_lossy(&buf).contains("crew-deck-zsh-"), "ZDOTDIR temporaneo rimasto");
        t.kill(id);
    }

    #[test]
    fn each_tab_has_its_own_tty() {
        let dir = tempfile::tempdir().unwrap();
        let t = PtyService::default();
        let (a, _ra) = apri(&t, dir.path());
        let (b, _rb) = apri(&t, dir.path());
        let e = t.elenco();
        let (ta, tb) = (e[0].tty.clone().unwrap(), e[1].tty.clone().unwrap());
        assert!(ta.starts_with("/dev/tty") && tb.starts_with("/dev/tty"), "{ta} {tb}");
        assert_ne!(ta, tb);
        t.kill(a);
        t.kill(b);
    }

    #[test]
    fn the_foreground_program_is_seen_only_while_it_runs() {
        let dir = tempfile::tempdir().unwrap();
        let t = PtyService::default();
        let (id, rx) = apri(&t, dir.path());
        let mut buf = Vec::new();
        t.write(id, b"echo PRONTO_$((2+2))\r").unwrap();
        aspetta(&rx, b"PRONTO_4", &mut buf);
        assert_eq!(t.primo_piano(id), None, "al prompt la shell è in primo piano");
        t.write(id, b"sleep 30\r").unwrap();
        let limite = Instant::now() + Duration::from_secs(5);
        while t.primo_piano(id).is_none() && Instant::now() < limite { std::thread::sleep(Duration::from_millis(50)); }
        assert!(t.primo_piano(id).is_some(), "sleep non risulta in primo piano");
        t.write(id, b"\x03").unwrap();
        let limite = Instant::now() + Duration::from_secs(5);
        while t.primo_piano(id).is_some() && Instant::now() < limite { std::thread::sleep(Duration::from_millis(50)); }
        assert_eq!(t.primo_piano(id), None, "dopo Ctrl+C torna la shell");
        t.kill(id);
    }

    #[test]
    fn closing_the_app_kills_a_program_that_ignores_sighup_before_returning() {
        let dir = tempfile::tempdir().unwrap();
        let t = PtyService::default();
        let (id, rx) = apri(&t, dir.path());
        let mut buf = Vec::new();
        let pidfile = dir.path().join("pid");
        t.write(id, format!("/usr/bin/python3 -c 'import os,signal,time; signal.signal(signal.SIGHUP, signal.SIG_IGN); open(\"{}\",\"w\").write(str(os.getpid())); print(\"OSTINATO\", flush=True); time.sleep(60)'\r", pidfile.display()).as_bytes()).unwrap();
        aspetta(&rx, b"OSTINATO\r\n", &mut buf);
        let pid: i32 = fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
        t.kill_tutte();
        // l'app esce subito dopo: il SIGKILL non può restare affidato a un thread
        std::thread::sleep(Duration::from_millis(100));
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "dopo kill_tutte il programma è ancora vivo");
    }

    #[test]
    fn the_tab_closes_when_the_shell_exits_even_if_a_background_job_keeps_the_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let t = PtyService::default();
        let (id, rx) = apri(&t, dir.path());
        let mut buf = Vec::new();
        t.write(id, b"sleep 20 & disown; echo STACCATO_$((1+1))\r").unwrap();
        aspetta(&rx, b"STACCATO_2", &mut buf);
        t.write(id, b"exit 3\r").unwrap();
        assert_eq!(aspetta_fine(&rx, Duration::from_secs(5)), Some(3));
        assert_eq!(t.vive(), 0);
        t.kill(id);
    }
}
