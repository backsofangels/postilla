# Primo prototipo

Obiettivo: scrivere un articolo, vederne il PDF e non perdere nessuna versione, su un progetto vero.

## Tappe
1. **Scheletro.** App Tauri che si avvia. Si apre una cartella, si vedono i file, si modifica e salva un `.tex`.
2. **PDF.** Compilazione con TeX Live o MiKTeX, oppure con Tectonic se mancano, anteprima con PDF.js, errori mostrati in parole semplici con la riga. L'inclusione di Tectonic nell'app viene dopo.
3. **Versioni.** "Salva versione", elenco delle versioni, confronto, "Torna a questa versione" (crea una nuova versione).
4. **Sincronizza.** Con un remoto già configurato, usando le credenziali Git del computer. In caso di conflitto, per ora, fermarsi senza toccare i file e spiegarlo.

Tra la tappa 3 e la 4 si aggiunge il blocco **Scrittura**: ricerca e sostituzione, gestione dei file, suggerimenti mentre si scrive.

## Dopo
- "Scegli il testo" per i conflitti
- Postille al margine (modifiche degli altri, commenti)
- Varianti
- Accesso con GitHub e inviti dall'app
- SyncTeX

## Prima prova con un'utente
Alla fine della tappa 3: modificare un articolo, salvare una versione, tornare al testo di prima.
