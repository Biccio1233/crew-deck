# Terminale, passo 1 — più sessioni e finestra con il terminale al centro

Data: 2026-12-03 · Ramo: `terminale` · Riferimenti: `docs/SPEC-terminale.md`, `SPEC.md` §11

## Perché
Crew Deck guarda gli agenti da fuori e deve indovinare in quale terminale girano. Fabrizio vuole le funzioni di Crew Deck (chi ti aspetta, Carteggio) dentro il terminale dove lavora. Questo passo crea la base: sessioni di shell vere dentro Crew Deck, con la Plancia sempre in vista accanto.

## Approcci considerati
- **A. Terminale come quarta linguetta** accanto a Plancia, Carteggio e Debriefing. Cambiamento minimo, ma Plancia e terminale non si vedono insieme: andrebbe rifatto più avanti.
- **B. Terminale al centro, Plancia come barra laterale** (scelto da Fabrizio, 03/12). È la forma finale del prodotto: mentre si scrive si vede chi aspetta. Carteggio e Debriefing si aprono nell'area centrale al posto del terminale.

## Obiettivi del passo
1. Motore PTY a più sessioni: ogni sessione ha un ID, il suo processo, la sua cartella e il suo stato.
2. Finestra B: barra laterale con le sessioni (prima quelle del terminale, poi quelle degli agenti viste dalla Plancia), area centrale con le schede del terminale.
3. Nuova scheda, scheda attiva, chiusura con conferma se il processo è vivo.

## Non obiettivi (passi successivi)
OSC 133/7, cronologia, suggerimenti, editor Markdown, copia alla selezione, ripristino al riavvio, «Nascondi», collegamento delle sessioni interne alla Plancia e al Carteggio.

## Anti-obiettivi
- Rompere il monitor di oggi: Plancia, Apri, Riprendi, Carteggio e Debriefing devono funzionare come prima (test esistenti verdi).
- Terminare un processo senza una scelta esplicita dell'utente.

## Disegno

**Motore (`src-tauri/src/pty.rs`)**
- `PtyService` tiene una mappa `id → Sessione`. Operazioni: `create(config, cols, rows) -> id`, `write(id, bytes)`, `resize(id, cols, rows)`, `kill(id)`, `subscribe(id, ascoltatore) -> Result`, `elenco()`.
- Gli ascoltatori di una sessione stanno in una lista condivisa con il thread che legge il PTY: ci si può abbonare a una sessione già viva; un ascoltatore che restituisce `false` viene tolto e la shell continua.
- Il processo si termina solo con `kill(id)` o con `kill_tutte()` alla chiusura esplicita dell'app; il `Drop` della sessione non uccide nulla.
- Stato per sessione: in esecuzione · terminata (codice) · errore di lettura («disconnessa»). L'errore di avvio torna come errore di `create`.
- Ogni sessione conserva la sua cartella di lavoro iniziale (`SessionConfig.working_directory`).

**Comandi Tauri**: `term_apri(cartella?, cols, rows, canale) -> id`, `term_scrivi(id, dati)`, `term_ridimensiona(id, cols, rows)`, `term_chiudi(id)`, `term_elenco()`. L'output arriva su un `Channel` per sessione, in base64.

**Interfaccia (`src/routes/+page.svelte`, componenti nuovi in `src/lib/`)**
- Barra laterale «Equipaggio»: sessioni del terminale (nome = cartella, stato) e sotto le sessioni degli agenti già lette dalla Plancia, in forma compatta. La Plancia completa resta raggiungibile.
- Area centrale: schede del terminale con «+»; Carteggio, Debriefing e Plancia completa si aprono al posto del terminale. I terminali restano montati e nascosti, così non si perde lo schermo cambiando vista.
- xterm.js con addon fit, scorrimento 10.000 righe.

## Scelte di Claude (correggibili)
- Cartella della nuova scheda: quella della scheda attiva; la prima scheda parte dalla cartella home. «Nuova scheda in…» usa il selettore di cartelle già presente.
- Niente memoria dell'output lato Rust per chi si riabbona: i terminali dell'interfaccia restano montati. Limite segnato con un commento `ponytail:`; si supera con un buffer circolare quando arriverà il processo in background (Fase 4).
- Chiusura della finestra con sessioni vive: si chiede conferma e poi si terminano; «Nascondi» arriva in un passo successivo.

## Verifica
- Test Rust: due sessioni con cartelle diverse indipendenti; abbonamento perso e rifatto su una sessione viva; `kill` di una non tocca l'altra; output veloce (`yes | head -100000`) arriva tutto; i test di oggi restano verdi.
- A mano (Fabrizio): aprire due schede, `cd` diversi, `top` e ridimensionamento, Ctrl+C, chiusura con processo vivo.
