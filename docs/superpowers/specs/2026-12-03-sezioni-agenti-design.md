# Sezioni e agenti: Crew Deck come terminale degli agenti

Data: 2026-12-03 · Stato: approvato dal proprietario (03/12), costruito sul ramo `plancia-laterale` · Segue A1b (Plancia nella colonna).

## Perché

Oggi Crew Deck ha due elenchi separati: i terminali (schede) e gli agenti (Plancia). Non sa quale agente gira in quale scheda, quindi il clic su un agente porta fuori dall'app. Il proprietario vuole che Crew Deck sia il terminale in cui nascono e lavorano gli agenti: un terminale nuovo è un agente nuovo, e gli agenti dello stesso progetto si vedono e si raggiungono insieme.

## Il modello

- **Sezione** = un progetto, cioè una cartella. Gli agenti che lavorano in `crew-deck` stanno nella sezione `crew-deck`. Si riconosce da sola dalla cartella dell'agente.
- **Agente** = una sessione di Claude Code o Codex con il suo terminale.
- **«+»** chiede la cartella e l'agente (Claude, Codex, oppure «Solo terminale») e apre una scheda con l'agente già avviato nella cartella.
- **Colonna di sinistra**: un elenco unico, raggruppato per sezione; sotto ogni sezione i suoi agenti con lo stato della Plancia (ti aspetta, al lavoro, finito) e, per quelli fuori da Crew Deck, l'etichetta del posto («in cmux», «in Ghostty»). Le shell semplici compaiono nella sezione della loro cartella con l'etichetta «shell».
- **Schede in alto**: gli agenti (e le shell) della sezione scelta, uno per scheda.
- **Clic su un agente**:
  - gira in Crew Deck → si apre la sua sezione e la sua scheda;
  - è finito o chiuso → una scheda nuova nella sua cartella riprende la conversazione (`claude --resume <id>`, `codex resume <id>`);
  - gira ancora in cmux o Ghostty → scelta «Vai in cmux» oppure «Sposta qui»; «Sposta qui» chiede di chiudere prima la copia esterna, poi la riprende in una scheda di Crew Deck.

## Scelte del proprietario (03/12)

1. Sezione = progetto/cartella (non gruppi fatti a mano).
2. Agenti esterni visibili nella loro sezione, con «Vai» o «Sposta qui».
3. «Solo terminale» resta possibile, con l'etichetta «shell».

## Approcci considerati

- **Collegare agente e scheda dal terminale (scelto)**: la Plancia sa già il `tty` di ogni agente vivo (`posizione.tty`); ogni scheda di Crew Deck ha il suo `tty` (`MasterPty::tty_name`). Stesso `tty` = l'agente gira in quella scheda. Funziona anche per un agente avviato a mano dentro una scheda. Costo basso, nessun file nuovo da scrivere.
- Segnare la scheda al lancio (variabile d'ambiente o id passato all'agente): preciso, ma perde gli agenti avviati a mano e quelli ripresi.
- Leggere i processi figli della shell: funziona, ma è più lento e fragile del `tty`.

## Cosa non cambia

Carteggio e Debriefing restano al centro. I filtri e i dettagli della Plancia restano (filtri in cima alla colonna, dettagli con la freccia). Gli interruttori «Riassunti automatici» e «Automatiche» restano nella barra.

## Fuori da questo passo

Gruppi fatti a mano; sopravvivenza delle schede alla chiusura dell'app (A9); worktree e diff per agente (A7).

## Lasciato a chi costruisce

Ordine delle sezioni (consigliato: prima quelle con qualcuno che aspetta, poi per ultima attività); nome mostrato della sezione (ultima parte della cartella, con il percorso nel suggerimento); cosa mostra una sezione senza agenti vivi (gli ultimi finiti, compatti).

## Fatto quando

- «+» → Claude in una cartella apre una scheda con Claude avviato, nella sezione giusta, e la riga compare nella colonna;
- due agenti nella stessa cartella stanno nella stessa sezione e in alto si vedono come due schede;
- clic su un agente di Crew Deck porta alla sua scheda; su uno finito lo riprende in una scheda nuova; su uno in cmux offre «Vai» e «Sposta qui»;
- «Solo terminale» apre una shell con l'etichetta «shell»;
- test del collegamento `tty` → scheda; test verdi; prova a mano.
