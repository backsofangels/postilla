# Changelog

## [0.10.0-beta.1] - 2026-12-28

Pre-release per provare l'aggiornamento automatico. Va installata a mano.

## Aggiunto

- Aggiornamento automatico: Postilla avvisa se c'è una versione nuova e la installa solo se lo scegli tu, dopo aver salvato il lavoro. Nelle Impostazioni si spegne il controllo all'avvio (che contatta GitHub), si cercano gli aggiornamenti a mano e si possono ricevere anche le versioni di prova (nightly, cioè pre-release meno provate; spento di default). I pacchetti sono firmati per l'aggiornamento, non per il sistema: gli avvisi di Windows e macOS restano. Non è ancora stato provato con una release vera.

## [0.9.3] - 2026-12-27

Pre-release per provare MacTeX su un Mac. Installazione, avvertenze e limiti noti sono quelli della [0.9.1](https://github.com/backsofangels/postilla/blob/main/CHANGELOG.md).

## Aggiunto

- Su macOS, se MiKTeX non c'è, il PDF si può creare con MacTeX 2023 o successivo (BasicTeX non basta). MacTeX non scarica da solo i pacchetti che mancano. L'app con MacTeX non è ancora stata provata su un Mac.

## [0.9.2] - 2026-12-26

È ancora un prototipo. Installazione, avvertenze e limiti noti sono quelli della [0.9.1](https://github.com/backsofangels/postilla/blob/main/CHANGELOG.md): i pacchetti non sono firmati, Git e MiKTeX si installano a parte, e su macOS e Linux Postilla non è ancora stata provata da una persona.

## Aggiunto

- Modelli personali: salvi il progetto aperto con «Salva come modello» e lo scegli in «Nuovo progetto», da dove lo puoi anche eliminare. Restano fuori i commenti, la cronologia delle versioni e i file di compilazione. Il limite è di 500 file o 50 MB.

## [0.9.1] - 2026-12-26

Prima versione con pacchetti da scaricare. È ancora un prototipo: leggi prima [Avvertenze](#avvertenze) e [Limiti noti](#limiti-noti).

## Download

- **Windows**: zip portabile con `postilla.exe`. Non c'è un programma di installazione: scompatta lo zip in una cartella e avvia l'eseguibile. Lo zip contiene anche `LICENSE` e `THIRD-PARTY-LICENSES.txt`.
- **macOS**: file `.dmg`.
- **Linux**: pacchetto `.deb` e `AppImage`.

Tutti i pacchetti non sono firmati: Windows e macOS mostrano un avviso al primo avvio, che va confermato a mano. Git e MiKTeX non sono inclusi: si installano a parte (vedi la [guida](https://backsofangels.github.io/postilla/installa/)).

Pacchetti e sorgenti: <https://github.com/backsofangels/postilla/releases>

## Avvertenze

- Postilla è un prototipo. Tieni una copia del tuo lavoro: non affidare a Postilla l'unica copia di un testo.
- Dopo che hai dato il permesso di creare il PDF, il progetto può eseguire codice sul computer (per esempio `biber` con `biblatex`, e LuaLaTeX se lo attivi). Non c'è una sandbox. Apri solo progetti di cui ti fidi.
- Alcuni componenti di MiKTeX hanno vulnerabilità note che Postilla non può correggere.
- I nomi degli autori di versioni e commenti non sono verificati: chi scrive nel repository può usare qualsiasi nome.
- Su macOS e Linux i pacchetti non sono ancora stati provati da una persona.

## Aggiunto

### Scrittura

- Editor LaTeX con salvataggio automatico. Se un altro programma cambia il file, Postilla chiede che cosa fare.
- Ricerca e sostituzione nel file (`Ctrl+F`) e nel progetto (`Ctrl+Shift+F`).
- Suggerimenti per comandi, ambienti, etichette, file e citazioni. Le citazioni si cercano anche per autore o titolo.
- Creazione, rinomina ed eliminazione dei file. I file eliminati vanno nel cestino del sistema.
- Indice del documento e conteggio approssimativo delle parole.
- Controllo ortografico in italiano e inglese, con i dizionari di Windows (solo Windows).
- Nuovo progetto da un modello (articolo, tesi, relazione, lettera), in italiano o in inglese.
- Tavolozza dei simboli matematici (`Ctrl+Shift+M`).
- Tema chiaro, scuro o come il computer.
- Interfaccia in italiano e in inglese.

### PDF

- Compilazione dopo ogni salvataggio, con il PDF accanto al testo.
- Motori pdfLaTeX, XeLaTeX e LuaLaTeX. LuaLaTeX è spento finché non lo attivi da "Impostazioni" (`Ctrl+,`), dopo una conferma di sistema.
- Il file principale e il motore si scelgono dal pannello "Opzioni". Le scelte restano scritte nel testo con i commenti `% !TEX root` e `% !TEX program`, quindi arrivano anche ai collaboratori.
- Errori di LaTeX spiegati in parole semplici, con file e riga.
- Dal testo al PDF (`Ctrl+Shift+Invio`) e dal PDF al testo (doppio clic).
- "Scarica PDF" salva una copia del PDF dove scegli.
- Zoom dal 25% al 400%.

### Versioni e collaborazione

- Accesso a GitHub, GitLab.com e ad altri server GitLab, senza usare il terminale. Su GitHub e GitLab.com si entra dal browser oppure con una chiave personale.
- Apertura di un progetto condiviso dall'elenco dei propri progetti o dal suo indirizzo.
- Condivisione di un progetto che è solo sul proprio computer: su GitHub o GitLab Postilla crea un progetto privato; su un altro server usa un repository vuoto già esistente.
- Inviti ai colleghi su GitHub e GitLab, con un messaggio pronto da inviare.
- Versioni con un nome, confrontabili parola per parola. Tornare a una versione precedente ne crea una nuova; la storia resta.
- Sincronizzazione con un pulsante. Le modifiche di più persone si uniscono frase per frase.
- Se due persone hanno cambiato la stessa frase, Postilla mostra i due testi e un'anteprima del risultato. I file restano com'erano fino alla conferma.
- Commenti a margine con risposte, conservati in file JSON nella cartella `postille/`, fuori dai file LaTeX.
- Le righe cambiate dagli altri sono segnate a margine, con autore e data, finché non le segni come viste.
- Pannello "Programmi" che mostra se Git e MiKTeX sono installati, con le istruzioni per installarli.
- Installazione assistita dal pannello "Programmi", dopo una conferma: Git e MiKTeX con `winget` su Windows, Git con gli strumenti di Apple su macOS. Su Linux c'è la guida con i comandi. Non ancora provata con un'installazione vera.
- Un'unica finestra "Impostazioni" per i programmi, gli account, l'aspetto e LuaLaTeX.

### Distribuzione

- Test automatici e build dell'interfaccia su Linux a ogni invio su `main` e `develop` (workflow CI).
- Workflow di build per Windows, Linux e macOS, avviati dal tag di versione.
- Icona propria per Postilla.
- Guida all'installazione di Git e MiKTeX, in italiano e in inglese.
- Pagina del progetto in italiano e in inglese.

## Sicurezza

- Conferma nativa, con una finestra di sistema, prima di scaricare, creare un progetto, condividere, invitare, contattare un server sconosciuto o fare il primo sincronismo di una cartella.
- Permesso chiesto prima di ogni compilazione, e chiesto di nuovo dopo una sincronizzazione o un ritorno a una versione precedente che cambiano dei file.
- LaTeX non può avviare programmi esterni (`--disable-write18`). Bibliografia e indice li avvia Postilla.
- Figure EPS e PS non vengono convertite; con XeLaTeX le figure PSTricks possono mancare dal PDF, e Postilla lo segnala.
- Nessun programma Git viene avviato all'apertura di una cartella. Git parte solo quando serve a una funzione.
- Cartelle con impostazioni Git non accettate (per esempio `include`, proxy, certificati o credenziali locali) vengono rifiutate prima di avviare Git.
- Il token di accesso resta lontano dagli hook e dai comandi che scrivono file.
- La sincronizzazione si ferma se un indirizzo di invio locale porta a un altro computer. Le riscritture locali che cambiano destinazione o tolgono la cifratura vengono rifiutate.
- Gli indirizzi dei file grandi (Git LFS) devono essere server.
- Chiusi i rilievi della revisione di sicurezza interna.

## Limiti noti

- Accesso a GitHub provato dal vero; accesso a GitLab non ancora. La condivisione, gli inviti, la sincronizzazione e i conflitti tra due persone reali non sono ancora stati provati.
- L'accesso a GitHub chiede lo scope `repo`, che dà a Postilla accesso a tutti i repository dell'utente.
- macOS e Linux non sono mai stati provati da una persona. Non è stato verificato il riconoscimento di MiKTeX su macOS.
- Pacchetti non firmati.
- Solo MiKTeX: TeX Live, MacTeX e Tectonic non sono supportati.
- Il controllo ortografico funziona solo su Windows.
- Nessuna sandbox per la compilazione (vedi [Avvertenze](#avvertenze)).
