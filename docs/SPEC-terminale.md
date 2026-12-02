# Crew Deck — specifica del terminale e dei documenti

> Dal 02/12/2026 Crew Deck è anche il terminale in cui girano gli agenti, con un editor Markdown accanto. Questa specifica nasce dalla prova tecnica «Scrittoio» e si aggiunge a `SPEC.md` (§11), che resta valida per il monitor degli agenti.

Specifica di riferimento per il builder. Lo scope di questo rilascio è nella sezione 3 (Fase 0 e Fase 1). Tutto ciò che è nella sezione 6 è **fuori scope**: non implementarlo ora, ma non prendere decisioni che lo impediscano.

---

## 1. Prodotto in breve

App desktop locale per uso personale che riunisce in una sola finestra:
- un terminale reale con più sessioni (riferimento d'uso: i terminali moderni con blocchi di comando; nessun marchio, logo o identità visiva copiati, nessuna analisi dei loro programmi);
- un pannello Markdown affiancato con modifica inline (riferimento d'uso: Typora);
- lo stato degli agenti AI e il composer di prompt, che in Crew Deck esistono già (Plancia, Carteggio) e vanno collegati alle sessioni del terminale.

Flusso: apro un progetto → apro sessioni di terminale nella sua cartella → lancio CLI AI → apro un `.md` accanto → lo leggo/modifico senza perdere di vista la sessione → alla riapertura ritrovo tutto.

Obiettivo: meno cambi di contesto, non più schermate.

## 2. Ambiente e stack (decisi, non da valutare)

| Aspetto | Scelta |
|---|---|
| Esecuzione | Tutto in locale, sul computer dell'utente. Nessun server, nessun terminale esposto in rete. |
| Sistema | Solo macOS (Apple Silicon). Nessun supporto Windows/Linux in questo rilascio. |
| Shell | zsh (login shell dell'utente, `$SHELL`) |
| Shell app | **Tauri 2** (backend Rust, frontend web) |
| Frontend | TypeScript + **Svelte 5** (quello di Crew Deck), senza framework UI pesanti |
| Terminale (rendering) | **xterm.js** con addon fit, web-links, search, unicode11; WebGL renderer se disponibile |
| PTY | Crate Rust **portable-pty**; un processo PTY per sessione |
| Editor Markdown visuale | **Milkdown** (ProseMirror, Markdown come formato nativo) |
| Modalità sorgente | **CodeMirror 6** con linguaggio markdown |
| Evidenziazione codice | Shiki o highlight.js nei blocchi di codice |
| Watch file | Crate **notify** |
| Persistenza | **SQLite** (rusqlite) in un unico file nella cartella dati dell'app + JSON per layout/preferenze se più semplice |
| Segreti | Portachiavi di sistema (crate **keyring**). Mai in SQLite, JSON, log o frontend. |
| CLI AI da supportare | `claude` (Claude Code), `gemini` (Gemini CLI), `codex` (Codex CLI). In futuro forse altre (es. Kimi o CLI simili): nessuna logica cablata su un singolo fornitore, ogni CLI passa da un profilo generico. |

Nessun altro servizio, database o componente oltre a questi.

## 3. Scope di questo rilascio

### Fase 0 — Prova tecnica (prima di qualsiasi rifinitura grafica)

Una finestra minima che dimostri:
1. Una sessione PTY reale con zsh, avviata nella cartella di un progetto scelto dall'utente.
2. Input/output in tempo reale, colori ANSI, resize (SIGWINCH), Ctrl+C che arriva al processo.
3. Avvio di `claude`, `gemini` e `codex` dentro la sessione, ciascuno utilizzabile normalmente (se una CLI non è installata, messaggio chiaro, non un errore muto).
4. Apertura, modifica e salvataggio di un file `.md` dentro la cartella autorizzata.

Se uno di questi punti non funziona, fermarsi e riportarlo: non costruire l'interfaccia sopra un terminale finto.

### Fase 1 — Workspace di base

**Layout**
- Barra laterale sinistra (ridimensionabile, richiudibile, sezioni comprimibili): progetto, sessioni, file Markdown del progetto, impostazioni.
- Area centrale: schede delle sessioni, pulsante "+", nome progetto e directory corrente della sessione attiva.
- Pannello destro: editor Markdown con schede, ridimensionabile, richiudibile, espandibile.
- Barra di stato discreta: stato delle sessioni (attive / terminate / in errore). Niente grafici.
- Tre disposizioni: solo terminale · terminale + documento · documento espanso. Cambiare disposizione non chiude sessioni né documenti; chiudere il pannello non perde modifiche non salvate.

**Progetto**
- Un progetto = nome + cartella di lavoro. L'app accede solo alle cartelle dei progetti aperti (scelte con il selettore di sistema).
- In questa fase basta un progetto alla volta, ma il modello dati deve prevederne più d'uno.

**Terminale**
- Più sessioni indipendenti, ciascuna con il proprio processo e la propria directory.
- Il modello dati distingue sempre: *sessione* (scheda + PTY) → *processo in esecuzione* → (in futuro) *agente*.
- Stati visibili: in esecuzione, terminato (con exit code), errore di avvio, disconnesso.
- Chiusura di una scheda con un processo attivo: dialogo con tre scelte — Annulla · Nascondi (la sessione resta viva in background, riapribile dalla sidebar) · Termina e chiudi. Mai terminare in silenzio.
- Scorrimento con buffer configurabile (default 10.000 righe), ricerca nell'output (Cmd+F nel terminale).

**Vincoli architetturali da rispettare in Fase 1**
- Il backend gestisce i PTY in un modulo indipendente dalla finestra e dai componenti UI. Il modulo espone le operazioni `create`, `write`, `resize`, `kill` e `subscribe` per l'output. La perdita di un abbonamento all'output non termina il PTY. In Fase 4 il modulo passerà in un processo in background e l'interfaccia vi si ricollegherà.
- Ogni sessione conserva la sua directory di lavoro in un campo proprio, distinto dalla directory del progetto. Per le sessioni ordinarie il valore iniziale è la cartella del progetto. Una sessione potrà usare la directory di un worktree dedicato in Fase 2.

**Integrazione shell (indispensabile per cronologia e suggerimenti)**
- All'avvio della sessione, iniettare uno snippet zsh (via `ZDOTDIR` temporaneo che fa source del `.zshrc` dell'utente e poi aggiunge i propri hook) che emette le sequenze **OSC 133** (A = inizio prompt, B = inizio comando, C = inizio output, D = fine con exit code) e **OSC 7** (directory corrente).
- Con queste sequenze l'app sa: dove inizia e finisce ogni comando, la directory corrente, l'exit code.
- **Non intercettare i tasti** per ricostruire i comandi. Il testo del comando si legge dalla riga tra B e C.
- Se l'integrazione non è attiva (es. dentro ssh o una TUI), cronologia e suggerimenti dell'app semplicemente non sono disponibili, e la UI lo mostra.

**Copia alla selezione**
- Al rilascio del mouse dopo una selezione nel terminale, il testo selezionato va negli appunti, identico (nessun prompt o carattere aggiunto). Feedback discreto (toast di ~1 s), nessuna modale.
- Attiva di default, disattivabile in Impostazioni. Cmd+C resta disponibile.
- Con applicazioni che catturano il mouse (mouse reporting attivo, es. Claude Code, vim): Shift+trascinamento forza la selezione dell'app.
- Se la scrittura negli appunti fallisce: messaggio chiaro + selezione mantenuta per Cmd+C.
- Selezionare o copiare non esegue né incolla mai nulla.

**Cronologia e autocompletamento**
- Cronologia persistente in SQLite: comando, directory, progetto, timestamp, exit code.
- Registrata **solo** dai comandi delimitati da OSC 133 al prompt della shell. Mai input dentro programmi interattivi, mai input di password (se il terminale è in modalità senza echo, non registrare).
- Filtro segreti prima del salvataggio: scarta i comandi che contengono pattern tipo `token=`, `password`, `Bearer `, `sk-`, `export *_KEY=`, ecc.
- Pausa della registrazione (toggle nella barra di stato) e cancellazione di singole voci o di tutta la cronologia.
- Ricerca: Ctrl+R apre un pannello di ricerca dell'app (sovrapposto in basso, non modale).
- Suggerimento inline (ghost text in grigio dopo il cursore) **solo quando la shell è al prompt** (dopo OSC 133;B, prima di C). Ordine: stessa directory/progetto → recenti → frequenti.
- Accettazione con → (freccia destra) a fine riga: il testo viene scritto nel PTY **senza Invio**. L'utente conferma con Invio.
- Tab resta alla shell: l'autocompletamento di zsh non va toccato.

**Editor Markdown**
- Apertura di `.md` dalla sidebar, nuovo documento, Salva (Cmd+S), Salva con nome, chiusura con avviso se ci sono modifiche non salvate.
- Modifica inline in stile Typora (Milkdown): titoli, paragrafi, liste, checklist, citazioni, link, tabelle, blocchi di codice con evidenziazione.
- Commutazione a sorgente (CodeMirror) e ritorno. **Fedeltà**: il file salvato non deve perdere contenuti che l'editor non gestisce (HTML grezzo, front matter YAML, note a piè di pagina): se un nodo non è supportato, conservalo come blocco grezzo.
- Indice dei titoli navigabile, ricerca nel documento, percorso del file visibile, indicatore di modifiche non salvate.
- Pulsante "copia" sui blocchi di codice. Nessun codice dei documenti viene mai eseguito.
- Rendering sicuro: niente script, niente HTML attivo eseguibile.

**Persistenza e ripristino**
- Alla riapertura: ultimo progetto, disposizione e dimensioni dei pannelli, documenti aperti, preferenze, cronologia.
- Le sessioni del terminale **non** vengono riavviate: la sidebar mostra le sessioni precedenti come "chiusa" con l'ultima directory, e un pulsante "Riapri" che avvia un nuovo processo su richiesta.

**Design**
- Tema scuro di default, chiaro opzionale. Font monospaziato nel terminale, font leggibile nei documenti.
- Colori soprattutto per gli stati. Pochi pulsanti. Nessuna dashboard, card grandi, animazioni decorative.
- Interfaccia in italiano; comandi e contenuti restano nella loro lingua.
- Scorciatoie: tutte quelle dell'app usano Cmd; non rubare combinazioni Ctrl+lettera alla shell (eccetto Ctrl+R gestito come sopra, disattivabile).

## 4. Regola unica sulla verità dei dati

Nessuna funzione simulata nella modalità normale. Se qualcosa non è disponibile (CLI assente, integrazione shell non attiva, appunti bloccati, file non accessibile), la UI lo dice con un messaggio chiaro. Eventuali mock di sviluppo stanno dietro un flag esplicito e sono etichettati come tali.

## 5. Test di accettazione (Fase 0 e 1)

Ogni test deve essere verificabile a mano e, dove possibile, con un test automatico.

1. **Terminale** — Apro un progetto, eseguo `ls -la` e `echo $PWD`: vedo l'output reale della cartella del progetto.
2. **CLI AI** — Avvio `claude`, `gemini` e `codex` in tre schede, li uso, Ctrl+C li interrompe, il resize della finestra si riflette in tutti e tre.
3. **Sessioni** — Due schede con directory diverse restano indipendenti; chiudere quella con un processo attivo mostra le tre scelte.
4. **Copia** — Seleziono testo nel terminale e lo trovo negli appunti senza premere nulla, identico.
5. **Cronologia** — Eseguo un comando, chiudo e riapro l'app, lo ritrovo con Ctrl+R.
6. **Suggerimento** — Digito l'inizio di un comando già usato: vedo il ghost text, → lo accetta, il comando **non** parte finché non premo Invio.
7. **Segreti** — `export API_KEY=abc123` non compare nella cronologia salvata.
8. **Markdown** — Apro un `.md`, lo modifico inline con il terminale visibile, salvo; un `diff` mostra solo le mie modifiche (nessun contenuto perso o riformattato a sorpresa).
9. **Ripristino** — Riapro l'app: ritrovo progetto, documenti e layout; nessuna sessione appare "in esecuzione".
10. **Errori** — Un comando inesistente e una cartella senza permessi producono messaggi chiari.

Al termine, riportare: cosa funziona, cosa è stato verificato e come, cosa richiede configurazione, limiti rimasti.

## 6. Fuori scope (fasi successive — non implementare ora)

**Fase 2 — Profili CLI e agenti** (in gran parte già in Crew Deck: lettori dei registri, motore degli stati, hook, numero sul Dock. Il lavoro è collegarli alle sessioni del terminale.)
- Profili configurabili: nome, comando, argomenti, directory, riferimenti a variabili d'ambiente (valori nel portachiavi), capacità dichiarate. Crea/modifica/duplica/verifica disponibilità (`which`).
- Agente = sessione avviata da un profilo AI. Dati: nome, profilo, progetto, obiettivo, stato, avvio, durata, ultima attività, sessione collegata.
- Stati: in esecuzione · in attesa dell'utente · completato · errore · interrotto · sconosciuto.
- Profili predefiniti per `claude`, `gemini`, `codex`; aggiungerne uno nuovo (es. Kimi) deve richiedere solo configurazione, non codice.
- Ogni profilo dichiara le proprie capacità (eventi strutturati sì/no, rilevamento attesa input sì/no, ecc.): non assumere che le tre CLI espongano le stesse funzioni.
- Fonti di stato in ordine di affidabilità: (1) eventi strutturati della CLI che scrivono su un socket/file locale dell'app — per Claude Code gli hook (`Notification`, `Stop`, ecc.); per Codex e Gemini CLI verificare nella documentazione attuale quali hook o notifiche espongono e usarli se esistono; (2) dati del processo (vivo, exit code); (3) deduzioni dall'output, sempre etichettate come tali. Niente percentuali inventate.
- Riepilogo in barra di stato: "3 in esecuzione · 1 in attesa · 2 completati".

- Coda unica delle approvazioni per tutte le sessioni. Ogni richiesta in attesa dell'utente genera una notifica nativa macOS. L'elenco mostra il comando o la modifica proposta e apre direttamente la sessione corrispondente. «In attesa» è lo stato più visibile dell'interfaccia.
- Worktree per agente. L'opzione «Avvia agente in un worktree» crea un worktree Git e un ramo dedicati, avvia la CLI in quella directory e mostra il ramo nella scheda. L'unione del ramo o l'eliminazione del worktree richiedono un comando esplicito dell'utente e una conferma.
- Diff per sessione. La vista «Cosa è cambiato» mostra, tramite Git, i file modificati dall'agente e il relativo diff.

**Fase 3 — Contesto, composer e documenti collegati**
- Composer apribile vicino al terminale (pannello, non modale): scrittura libera, template, prompt recenti, selezione Markdown inserita esplicitamente come contesto.
- Miglioramento AI opzionale via API [DA COMPLETARE: provider], distinto dalle CLI; mostra esattamente cosa viene inviato; non inventa requisiti; separa testo originale e proposte.
- Inserimento nella sessione scelta tramite bracketed paste, **senza Invio**; alternativa: copia negli appunti.
- Rilevamento modifiche esterne ai file aperti: ricarica automatica se non ci sono modifiche locali; altrimenti conflitto con confronto/salva copia.
- Salvare una selezione dell'output del terminale in un nuovo `.md`, con conferma del percorso.

- Blocchi di comando ricavati dai delimitatori OSC 133. Per ogni blocco si può copiare il comando, copiare l'output senza codici ANSI, inviare l'output al composer o salvarlo come `.md`.
- La barra laterale mostra `CLAUDE.md`, `AGENTS.md` e `GEMINI.md` del progetto, li apre nell'editor e segnala eventuali disallineamenti tra i file.
- Ricerca nell'output di tutte le sessioni del progetto.

**Fase 4 — Robustezza**
- Più progetti, riconnessione a sessioni nascoste, accessibilità, scorciatoie documentate, test di integrazione.
- Un processo in background, sul modello di tmux, mantiene vivi i PTY a finestra chiusa. Alla riapertura l'interfaccia si ricollega. Una sessione appare attiva solo se il relativo processo esiste.
- Prima di avviare un agente, l'utente può creare un punto di ripristino dello stato del repository tramite un commit o uno stash di sicurezza.
