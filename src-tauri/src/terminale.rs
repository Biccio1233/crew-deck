//! Comandi del terminale interno: collegano il servizio PTY (`pty.rs`) all'interfaccia.
//! L'output arriva su un canale per sessione come byte grezzi; i cambi di stato come evento `terminale-stato`.
use crate::pty::{Event, Info, PtyService, SessionConfig};
use serde::Serialize;
use std::path::PathBuf;
use tauri::{ipc::{Channel, InvokeResponseBody}, AppHandle, Emitter, State};

#[derive(Clone, Serialize)]
struct CambioStato {
    id: u64,
    codice: Option<u32>,
    errore: Option<String>,
}

/// Sessione aperta: l'interfaccia riceve la cartella vera, così una scheda nuova parte da lì (non da «~»).
#[derive(Serialize)]
pub struct Aperta {
    id: u64,
    cartella: String,
    tty: Option<String>,
}

/// Comando da avviare nella scheda appena aperta: solo valori fissi, mai testo libero dalla pagina.
fn comando_avvio(avvio: &str) -> Result<String, String> {
    // mai un trattino in testa: l'agente lo leggerebbe come opzione
    let id_valido = |id: &str| id.starts_with(|c: char| c.is_ascii_alphanumeric()) && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    match avvio.split(':').collect::<Vec<_>>().as_slice() {
        ["claude"] => Ok("claude".into()),
        ["codex"] => Ok("codex".into()),
        ["riprendi", "claude", id] if id_valido(id) => Ok(format!("claude --resume {id}")),
        ["riprendi", "codex", id] if id_valido(id) => Ok(format!("codex resume {id}")),
        _ => Err("Avvio non valido.".into()),
    }
}

/// Cartella in cui parte la shell: quella indicata, altrimenti la home.
fn cartella_di_partenza(cartella: Option<String>) -> Result<PathBuf, String> {
    let dir = match cartella {
        Some(c) if !c.is_empty() => PathBuf::from(c),
        _ => dirs::home_dir().ok_or("Cartella home non trovata.")?,
    };
    if !dir.is_dir() {
        return Err(format!("La cartella non esiste o non è accessibile: {}", dir.display()));
    }
    Ok(dir)
}

/// Apre una sessione nella cartella indicata (o nella home) e manda l'output sul canale.
/// Avvia l'agente nella scheda: la pagina lo chiama quando la shell arriva al primo prompt.
#[tauri::command]
pub fn term_avvia(pty: State<PtyService>, id: u64, avvio: String) -> Result<(), String> {
    let comando = comando_avvio(&avvio)?;
    pty.write(id, format!("{comando}\r").as_bytes()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn term_apri(app: AppHandle, pty: State<PtyService>, cartella: Option<String>, segno: String, cols: u16, rows: u16, output: Channel<InvokeResponseBody>) -> Result<Aperta, String> {
    let dir = cartella_di_partenza(cartella)?;
    if segno.len() < 16 || segno.len() > 64 || !segno.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') { return Err("Segno non valido.".into()); }
    let testo = dir.to_string_lossy().into_owned();
    // l'ascoltatore è registrato prima che la shell scriva: il primo prompt non si perde
    let id = pty.create(SessionConfig { working_directory: dir, segno }, cols, rows, move |id| Box::new(move |e: &Event| match e {
        Event::Output(b) => output.send(InvokeResponseBody::Raw(b.clone())).is_ok(),
        Event::Exit(c) => { let _ = app.emit("terminale-stato", CambioStato { id, codice: Some(*c), errore: None }); true }
        Event::Error(m) => { let _ = app.emit("terminale-stato", CambioStato { id, codice: None, errore: Some(m.clone()) }); true }
    })).map_err(|e| format!("La shell non è partita: {e}"))?;
    let tty = pty.elenco().into_iter().find(|i| i.id == id).and_then(|i| i.tty);
    Ok(Aperta { id, cartella: testo, tty })
}

#[tauri::command]
pub fn term_scrivi(pty: State<PtyService>, id: u64, dati: String) -> Result<(), String> {
    pty.write(id, dati.as_bytes()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn term_ridimensiona(pty: State<PtyService>, id: u64, cols: u16, rows: u16) -> Result<(), String> {
    pty.resize(id, cols, rows).map_err(|e| e.to_string())
}

/// Termina la sessione: l'interfaccia lo chiama solo dopo la conferma dell'utente se il processo è vivo.
#[tauri::command]
pub fn term_chiudi(pty: State<PtyService>, id: u64) {
    pty.kill(id);
}

/// Il programma in primo piano nella scheda (es. «ssh server1»), o nulla se c'è la shell al prompt.
#[tauri::command]
pub async fn term_primo_piano(pty: State<'_, PtyService>, id: u64) -> Result<Option<String>, String> {
    let Some(g) = pty.primo_piano(id) else { return Ok(None) };
    // ponytail: `ps` invece di sysctl KERN_PROCARGS2; si chiama ogni secondo e mezzo solo per le schede vive
    let uscita = tauri::async_runtime::spawn_blocking(move || std::process::Command::new("/bin/ps").args(["-o", "args=", "-p", &g.to_string()]).output())
        .await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
    Ok(nome_programma(&String::from_utf8_lossy(&uscita.stdout)))
}

/// Nome corto del programma per l'etichetta: solo il comando («/usr/bin/top» → «top»), mai gli argomenti,
/// che possono contenere segreti; per ssh e mosh si aggiunge il server («ssh server1»).
fn nome_programma(args: &str) -> Option<String> {
    let mut parti = args.split_whitespace();
    let primo = parti.next()?;
    let nome = primo.rsplit('/').next().unwrap_or(primo).trim_start_matches('-');
    if nome.is_empty() { return None; }
    // il server è il primo argomento che non è un'opzione (né il valore di un'opzione): quello che segue è il comando remoto
    let server = ["ssh", "mosh"].contains(&nome).then(|| {
        let mut salta = false;
        parti.find(|a| {
            if std::mem::take(&mut salta) { return false; }
            if let Some(o) = a.strip_prefix('-') { salta = o.len() == 1 && "BbcDEeFIiJLlmOopQRSWw".contains(o); return false; }
            true
        })
    }).flatten();
    let tutto = match server { Some(s) => format!("{nome} {s}"), None => nome.to_string() };
    Some(if tutto.chars().count() > 32 { format!("{}…", tutto.chars().take(31).collect::<String>()) } else { tutto })
}

#[tauri::command]
pub fn term_elenco(pty: State<PtyService>) -> Vec<Info> {
    pty.elenco()
}

/// Chiusura della finestra confermata dall'utente: termina tutte le sessioni ed esce.
#[tauri::command]
pub fn term_esci(app: AppHandle, pty: State<PtyService>) {
    pty.kill_tutte();
    app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::{cartella_di_partenza, comando_avvio, nome_programma};

    #[test]
    fn solo_comandi_di_avvio_fissi() {
        assert_eq!(comando_avvio("claude").as_deref(), Ok("claude"));
        assert_eq!(comando_avvio("codex").as_deref(), Ok("codex"));
        assert_eq!(comando_avvio("riprendi:codex:abc-123").as_deref(), Ok("codex resume abc-123"));
        assert_eq!(comando_avvio("riprendi:claude:0a1b-2c").as_deref(), Ok("claude --resume 0a1b-2c"));
        assert!(comando_avvio("riprendi:claude:a;rm").is_err());
        assert!(comando_avvio("riprendi:claude:").is_err());
        assert!(comando_avvio("riprendi:codex:--help").is_err());
        assert!(comando_avvio("bash").is_err());
        assert!(comando_avvio("claude:extra").is_err());
    }

    #[test]
    fn il_nome_del_programma_e_corto_e_senza_percorso() {
        assert_eq!(nome_programma("/usr/bin/ssh server1\n").as_deref(), Some("ssh server1"));
        assert_eq!(nome_programma("ssh -p 2222 -i chiave utente@server1").as_deref(), Some("ssh utente@server1"));
        assert_eq!(nome_programma("ssh server1 mysql -pSEGRETO db").as_deref(), Some("ssh server1"));
        assert_eq!(nome_programma("top").as_deref(), Some("top"));
        assert_eq!(nome_programma("").as_deref(), None);
        // gli argomenti possono contenere segreti: non vanno nell'etichetta
        assert_eq!(nome_programma("mysql -pSEGRETO db").as_deref(), Some("mysql"));
    }

    #[test]
    fn senza_cartella_parte_dalla_home_vera() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(cartella_di_partenza(None).unwrap(), home);
        assert_eq!(cartella_di_partenza(Some(String::new())).unwrap(), home);
    }

    #[test]
    fn la_tilde_non_e_una_cartella() {
        // la scheda nuova deve ricevere la cartella vera della scheda attiva, mai «~»
        assert!(cartella_di_partenza(Some("~".into())).is_err());
        let tmp = std::env::temp_dir();
        assert_eq!(cartella_di_partenza(Some(tmp.to_string_lossy().into())).unwrap(), tmp);
    }
}
