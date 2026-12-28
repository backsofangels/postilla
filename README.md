<p align="center">
  <img src="docs/header.webp" alt="Postilla: un foglio di articolo LaTeX con segni di correzione e commenti a margine" width="800">
</p>

# Postilla

Editor LaTeX per il computer, con commenti a margine e versioni, per scrivere un articolo a più mani attraverso un repository Git, anche se qualcuno Git non lo conosce.

[Pagina del progetto](https://backsofangels.github.io/postilla/), anche [in inglese](https://backsofangels.github.io/postilla/en/).

[![CI](https://github.com/backsofangels/postilla/actions/workflows/ci.yml/badge.svg)](https://github.com/backsofangels/postilla/actions/workflows/ci.yml)
[![Licenza: Apache 2.0](https://img.shields.io/badge/licenza-Apache%202.0-blue)](LICENSE)
![Piattaforme: Windows, Linux, macOS](https://img.shields.io/badge/piattaforme-Windows%20%7C%20Linux%20%7C%20macOS-lightgrey)
![Stato: prototipo](https://img.shields.io/badge/stato-prototipo-orange)
[![Tauri 2](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)](https://v2.tauri.app/)

Chi scrive salva versioni, preme "Sincronizza" e lascia commenti a margine. Sotto c'è un normale repository Git, che i colleghi più tecnici possono continuare a usare dal terminale. La compilazione avviene sul computer e non serve un server di Postilla.

![La finestra di Postilla: i file del progetto, il testo LaTeX con un commento a margine e il PDF](docs/schermata.png)

## Stato del progetto

Postilla è un prototipo, alla versione 0.9.3. Prima di usarlo conviene sapere che:

- i pacchetti non sono firmati e, per funzionare, usano Git e MiKTeX installati sul computer (su macOS, al posto di MiKTeX, va bene anche MacTeX: vedi [Requisiti](#requisiti));
- su Windows 11 è stato provato, nella versione portabile; macOS e Linux non sono ancora stati provati da una persona, anche se il codice li prevede;
- l'accesso a GitHub è stato provato dal vero; GitLab no. Condivisione, inviti, apertura di un progetto condiviso, sincronizzazione e conflitti tra due persone reali non sono ancora stati provati;
- tieni una copia del tuo lavoro: non affidare a Postilla l'unica copia di un testo;
- dopo il sì alla creazione del PDF, il progetto può eseguire codice sul computer, e non c'è una sandbox. Apri solo progetti di cui ti fidi;
- alcuni componenti di MiKTeX hanno vulnerabilità note che Postilla non può correggere.

Il dettaglio è in [CHANGELOG.md](CHANGELOG.md), con avvertenze e limiti noti.

## Cosa fa

- **Scrittura**: editor LaTeX con salvataggio automatico, ricerca nel file e nel progetto, suggerimenti per comandi, etichette, file e citazioni.
- **PDF**: compilazione dopo ogni salvataggio, con il PDF accanto al testo, ed errori di LaTeX spiegati con file e riga.
- **Collaborazione**: versioni con un nome, sincronizzazione con un pulsante, commenti a margine.

Il dettaglio è nella sezione [Funzionalità](#funzionalità).

## Funzionalità

### Scrittura

- Salvataggio automatico. Se un altro programma ha cambiato il file, Postilla si ferma e chiede che cosa fare.
- Ricerca e sostituzione nel file (`Ctrl+F`) e in tutto il progetto (`Ctrl+Shift+F`).
- Suggerimenti per comandi, ambienti, etichette, file e citazioni. Le citazioni si trovano anche per autore o titolo.
- Creazione, rinomina ed eliminazione dei file. Quelli eliminati vanno nel cestino del sistema.
- Indice del documento, con il conteggio approssimativo delle parole.
- Nuovo progetto da un modello (articolo, tesi, relazione, lettera), in italiano o in inglese. La prima compilazione può scaricare i pacchetti mancanti.
- Modelli personali: il progetto aperto si salva come modello e si sceglie in «Nuovo progetto».
- Tavolozza dei simboli matematici (`Ctrl+Shift+M`).
- Tema chiaro, scuro o come il computer.
- Controllo ortografico con i dizionari di Windows: ogni lingua funziona solo se il suo controllo è installato nelle impostazioni di Windows. Solo su Windows.

### PDF

- Compilazione dopo ogni salvataggio, con il PDF accanto al testo.
- File principale e motore (pdfLaTeX, XeLaTeX, LuaLaTeX) si scelgono dal pulsante "Opzioni". LuaLaTeX è disattivato: si attiva per computer, da "Impostazioni" (`Ctrl+,`), dopo la conferma in una finestra di sistema. Le scelte del file principale e del motore sono scritte nel testo con i commenti `% !TEX root = ...` e `% !TEX program = ...`, quindi arrivano anche ai collaboratori con la sincronizzazione. Dal pannello non si può togliere `% !TEX root` da un capitolo: la riga si elimina a mano nel file.
- Prima di creare il PDF, con qualsiasi motore, Postilla mostra una finestra di sistema che chiede il permesso. Senza il sì non avvia alcun programma di compilazione. Dopo il sì il progetto può eseguire codice sul computer (`biber` con `biblatex`, e LuaLaTeX se attivato). Il sì vale finché il progetto è aperto: se una sincronizzazione o il ritorno a una versione precedente cambia dei file, viene richiesto di nuovo.
- Le figure EPS e PS non vengono convertite, per sicurezza: convertile in PDF. Per lo stesso motivo con XeLaTeX le figure PSTricks possono mancare dal PDF: Postilla lo segnala.
- Postilla non permette a LaTeX di avviare programmi esterni. È una difesa in più e non basta da sola. Pacchetti che chiamano `bibtex`, `makeindex`, `gregorio` e simili non funzionano da TeX: bibliografia e indice li avvia Postilla.
- Errori di LaTeX spiegati in parole semplici, con il file e la riga.
- "Scarica PDF" salva una copia del PDF dove si sceglie.
- Zoom dal 25% al 400%, con i pulsanti sopra il PDF o, quando la sezione del PDF è selezionata, con `Ctrl` (`Cmd` su macOS) e `+`, `-`, `0`. Il pulsante con la percentuale torna ad adattare le pagine alla larghezza.
- Dal testo al PDF: il pulsante "Mostra nel PDF" (`Ctrl+Shift+Enter`, `Cmd+Shift+Invio` su macOS) porta alla pagina e al punto della riga in cui si trova il cursore. Dal preambolo il riquadro può evidenziare uno spazio vuoto.
- Dal PDF al testo: un doppio clic su un punto del PDF porta alla riga da cui viene. Da tastiera, con il PDF selezionato, `Invio` fa lo stesso per ciò che si vede al centro.

### Versioni e collaborazione

- Accesso a GitHub, GitLab.com e ad altri server GitLab, senza passare dal terminale.
- Apertura di un progetto condiviso dall'elenco dei propri progetti o dal suo indirizzo.
- Condivisione di un progetto che è solo sul proprio computer: su GitHub o GitLab Postilla crea un progetto privato, su un altro server ne usa uno vuoto già esistente.
- Inviti ai colleghi su GitHub e GitLab, con un messaggio pronto da mandare.
- I progetti condivisi devono stare su un server (`http`, `https` o `ssh`): cartelle sul computer e unità di rete non sono supportate per la sincronizzazione.
- Versioni con un nome, confrontabili parola per parola. Tornare a una versione precedente ne crea una nuova.
- Sincronizzazione con un pulsante. Le modifiche di più persone si uniscono frase per frase.
- Se due persone hanno cambiato la stessa frase, Postilla mostra i due testi e un'anteprima del risultato. I file restano com'erano fino alla conferma.
- Commenti a margine con risposte, conservati fuori dai file LaTeX.
- I nomi degli autori di versioni e commenti non sono verificati: chi scrive nel repository può usare qualsiasi nome.
- Le righe cambiate dagli altri sono segnate a margine, con autore e data, finché non si segnano come viste. Dopo la riapertura di un progetto compaiono alla prima azione su versioni o sincronizzazione.

L'interfaccia è in italiano e in inglese.

## Download

I pacchetti si scaricano dalla pagina delle [release](https://github.com/backsofangels/postilla/releases):

- **Windows**: zip portabile con `postilla.exe`. Non c'è un programma di installazione: scompatta lo zip e avvia l'eseguibile.
- **macOS**: file `.dmg`.
- **Linux**: pacchetto `.deb` e `AppImage`.

Nessun pacchetto è firmato: Windows e macOS mostrano un avviso al primo avvio. Git e MiKTeX (o, su macOS, MacTeX) si installano a parte (vedi [Requisiti](#requisiti)). Per costruire il programma da sé, vedi [Compilare dai sorgenti](#compilare-dai-sorgenti).

## Aggiornamenti

Postilla può cercare da sé le versioni nuove su GitHub: all'apertura (si può spegnere) e con "Cerca aggiornamenti" nelle Impostazioni, dove si può anche attivare "Ricevi anche le versioni di prova (nightly)", spento di default: sono pre-release, meno provate. Non installa nulla senza il tuo sì, e prima di riavviarsi salva il testo aperto. Ogni aggiornamento è firmato: l'app rifiuta un pacchetto con un'altra firma o di un'altra versione. Su Windows sostituisce `postilla.exe` nella sua cartella, che deve essere scrivibile; su Linux il `.deb` chiede la password di amministratore. Se qualcosa non va, resta la versione di prima e c'è il link alla pagina di download. Se un aggiornamento su Windows si interrompe a metà e `postilla.exe` non c'è più, nella cartella rinomina `postilla.exe.old` in `postilla.exe`. Le versioni fino alla 0.9.3 vanno aggiornate a mano una volta.

## Requisiti

| Programma | A cosa serve | Note |
|---|---|---|
| [Git](https://git-scm.com/) 2.41 o successivo | Versioni e sincronizzazione | |
| [MiKTeX](https://miktex.org/download) | PDF | TeX Live e Tectonic non sono supportati, tranne MacTeX su macOS |
| [MacTeX](https://tug.org/mactex/) 2023 o successivo | PDF, solo su macOS | Alternativa a MiKTeX, usata se MiKTeX non c'è |

Per installarli c'è una [guida passo passo](https://backsofangels.github.io/postilla/installa/), anche [in inglese](https://backsofangels.github.io/postilla/installa/en/). Dentro Postilla, in "Impostazioni" > "Programmi", si vede che cosa è già pronto; dove è possibile c'è anche il pulsante "Installa" (o "Aggiorna"). Su Linux c'è solo la guida.

Postilla cerca e avvia i programmi di MiKTeX: su Windows ignora le altre distribuzioni LaTeX presenti sul computer, su Linux e macOS non è ancora verificato. Questo non rende sicuro compilare un progetto di cui non ci si fida.

Su macOS, se MiKTeX non c'è, Postilla usa MacTeX 2023 o successivo, preso solo da `/Library/TeX/texbin`. A differenza di MiKTeX, MacTeX non scarica da solo i pacchetti che mancano: si installano con TeX Live Utility. Con uno script, su un Mac automatico di GitHub con TeX Live 2026, sono state provate le opzioni con cui Postilla compila; l'app con MacTeX invece non è ancora stata provata. BasicTeX non basta.

## Compilare dai sorgenti

Servono Node.js 24 (oppure 22, dalla 22.12), Rust installato con [rustup](https://rustup.rs) e i [prerequisiti di Tauri 2](https://v2.tauri.app/start/prerequisites/) per il proprio sistema.

```sh
git clone https://github.com/backsofangels/postilla.git
cd postilla
npm install
npm run tauri dev
```

Il primo avvio compila la parte in Rust e può richiedere qualche minuto. Per il pacchetto da distribuire: `npm run tauri build`.

### Aprire un progetto condiviso

Si preme "Apri un progetto condiviso", si incolla l'indirizzo ricevuto da un collega, oppure quello della pagina del progetto nel browser, e si preme "Scarica e apri". Dopo l'accesso a GitHub o GitLab si può anche scegliere dall'elenco dei propri progetti. Se il progetto è già sul computer, basta "Apri una cartella".

Dove non si è fatto l'accesso da Postilla, valgono gli accessi già configurati in Git su quel computer. Se mancano, può comparire la finestra di accesso di Git: Postilla non vede la password. Gli indirizzi SSH funzionano solo con una chiave già pronta.

### Accedere a GitHub e GitLab

L'accesso serve per vedere l'elenco dei propri progetti, per condividerne uno su GitHub o GitLab e per invitare i colleghi. Richiede un account sul servizio e un indirizzo `https`.

L'accesso si fa dal browser, con un codice. Per GitHub è stato provato; per GitLab non ancora. In alternativa si usa una chiave personale (token): Postilla apre la pagina che la crea, già compilata, e la chiave si incolla nell'app. L'accesso a GitHub chiede lo scope `repo`, che dà accesso a tutti i repository dell'utente. Se il computer non può conservare l'accesso, questo dura fino alla chiusura dell'app.

Sugli altri server, per esempio uno in rete locale senza GitLab, gli accessi li dà chi li gestisce.

Se la cartella del progetto contiene impostazioni di Git che Postilla non accetta per sicurezza (per esempio `include`, proxy, certificati o credenziali locali), o se la sua cartella `.git` contiene collegamenti o prende oggetti da un altro repository (`git clone --shared`), il progetto si apre e si compila, ma non ha cronologia, commenti né sincronizzazione. Postilla lo segnala con un messaggio quando usi una di queste funzioni.

## Come tratta il repository

- Ogni versione è un commit. La storia non viene riscritta e l'invio non è mai forzato.
- I conflitti si calcolano prima di toccare i file del progetto.
- I file prodotti da LaTeX stanno nella cache dell'app, fuori dal progetto.
- La cartella `.git` di un progetto ricevuto da altri può far contattare un server a Windows. Aprire una cartella non avvia Git: parte quando usi una funzione che ne ha bisogno (per esempio versioni, sincronizzazione o l'invio di un commento) o dai il permesso di creare il PDF, e il contatto può avvenire anche se poi le impostazioni vengono rifiutate. Apri solo cartelle di cui ti fidi.
- I commenti sono file JSON nella cartella `postille/`, uno per messaggio. Il [formato è documentato](docs/POSTILLE.md) e leggibile da altri programmi.

La corrispondenza tra le parole dell'interfaccia e le operazioni di Git è in [`docs/GIT-SENZA-GIT.md`](docs/GIT-SENZA-GIT.md).

## Architettura

L'interfaccia è in TypeScript, con [CodeMirror 6](https://codemirror.net/) per l'editor e [PDF.js](https://mozilla.github.io/pdf.js/) per l'anteprima. Chiama i comandi [Tauri 2](https://v2.tauri.app/) scritti in Rust, che leggono i file e avviano i programmi Git e LaTeX installati sul computer.

```text
src/                    interfaccia
  i18n/                 testi in italiano e in inglese
  magic.ts              commenti % !TEX root e % !TEX program
  setup.ts              pannello Opzioni: file principale e motore
  programs.ts           pannello Programmi: Git e MiKTeX presenti o no
  settings.ts           pannello Impostazioni: programmi, account, aspetto, LuaLaTeX
  update.ts             avviso e impostazioni degli aggiornamenti
src-tauri/src/
  project.rs, files.rs  lettura, salvataggio e gestione dei file
  search.rs             ricerca nel progetto
  symbols.rs            etichette e citazioni per i suggerimenti
  compile.rs            compilazione LaTeX
  synctex.rs            dati SyncTeX: dalla riga del testo al punto del PDF e ritorno
  versions.rs           versioni e confronti
  versions/             apertura e condivisione di un progetto, sincronizzazione e conflitti
  accounts.rs           accesso a GitHub e GitLab
  services.rs           richieste a GitHub e GitLab: progetti, persone, inviti
  comments.rs           commenti
  update.rs             ricerca e installazione degli aggiornamenti
docs/                   formato dei commenti, tappe, corrispondenza con Git
  installa/             guida all'installazione, pubblicata con GitHub Pages
design/                 bozzetti
```

## Sviluppo

| Comando | Cartella | Che cosa fa |
|---|---|---|
| `npm run tauri dev` | radice | Avvia l'app e aggiorna l'interfaccia a ogni modifica |
| `npm run build` | radice | Controlla i tipi e prepara l'interfaccia |
| `npm test` | radice | Test dell'interfaccia |
| `cargo test` | `src-tauri` | Test della parte in Rust |
| `cargo test -- --include-ignored` | `src-tauri` | Aggiunge i test con i programmi LaTeX veri |

L'ultimo comando richiede MiKTeX.

### Controlli automatici

A ogni invio su `main` e `develop`, e sulle proposte di modifica, GitHub esegue i test e la build dell'interfaccia su Linux (workflow [CI](.github/workflows/ci.yml)). Un tag di versione avvia i workflow di build per Windows, Linux e macOS (workflow [Release](.github/workflows/release.yml)), che firmano i pacchetti, scrivono `latest.json` e preparano una bozza di release.

Per la firma servono i segreti `TAURI_SIGNING_PRIVATE_KEY` e `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`; la chiave pubblica sta in `src-tauri/tauri.conf.json`. Se la chiave privata si perde, le app installate non possono più aggiornarsi. Un tag con un suffisso, per esempio `v0.10.0-beta.1`, prepara una prerelease: quando la pubblichi, la vede chi ha attivato le versioni di prova, attraverso la release fissa `beta-channel`, che non va eliminata. Non pubblicare una prerelease più vecchia dell'ultima: le versioni di prova tornerebbero indietro.

## Roadmap

Verso la 1.0.0:

- prova con due persone reali: condivisione, inviti, sincronizzazione e conflitti;
- verifica reale dell'accesso a GitLab;
- prova su macOS e Linux da parte di una persona;
- controllo completo a mano dei pacchetti.

Dopo la 1.0.0:

- riordino del menu, con un menu "Progetto";
- nome ed email modificabili;
- rapporto diagnostico, da creare su richiesta;
- firma dei pacchetti;
- sandbox per la compilazione.

Le tappe già concluse sono in [`docs/PRIMO-PROTOTIPO.md`](docs/PRIMO-PROTOTIPO.md).

## Contribuire

Segnalazioni e proposte passano dalle [issue](https://github.com/backsofangels/postilla/issues). Per il codice:

1. Si parte da `develop`, con un branch `feature/<nome>`.
2. I messaggi di commit sono in inglese e seguono [Conventional Commits](https://www.conventionalcommits.org/).
3. I test devono passare e i testi nuovi dell'interfaccia vanno aggiunti in entrambe le lingue.
4. Le dipendenze devono avere una licenza compatibile con Apache 2.0. La GPL, per esempio, è esclusa.

[`PRODUCT.md`](PRODUCT.md) spiega a chi serve Postilla e perché.

## Licenza

[Apache 2.0](LICENSE)
