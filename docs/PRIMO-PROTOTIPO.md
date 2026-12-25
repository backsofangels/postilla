# Primo prototipo

Obiettivo: scrivere un articolo, vederne il PDF e non perdere nessuna versione, su un progetto vero.

## Tappe
1. **Scheletro.** App Tauri che si avvia. Si apre una cartella, si vedono i file, si modifica e salva un `.tex`.
2. **PDF.** Compilazione solo con MiKTeX, anteprima con PDF.js, errori mostrati in parole semplici con la riga. Prima di compilare si chiede se ci si fida del progetto. Dal testo al PDF con SyncTeX, con "Mostra nel PDF", e dal PDF al testo con un doppio clic o con Invio. File principale e motore si scelgono dal pulsante "Opzioni", con i commenti `% !TEX root` e `% !TEX program`.
3. **Versioni.** "Salva versione", elenco delle versioni, confronto, "Torna a questa versione" (crea una nuova versione).
4. **Sincronizza.** Con un remoto già configurato, usando le credenziali Git del computer. In caso di conflitto, i file non cambiano finché l'utente non sceglie.
5. **Scegli il testo.** Le frasi cambiate da entrambi si scelgono una per una, con l'anteprima. Le altre si uniscono da sole.
6. **Commenti.** A margine, accanto al testo, con risposte. Il formato è in `POSTILLE.md`.
7. **Progetto condiviso.** Si apre dal suo indirizzo, usando le credenziali Git del computer. Se lo scaricamento non riesce o si interrompe, il progetto già aperto resta com'era. Da provare con GitHub, GitLab e un server in rete locale.
8. **Account e inviti.** Si accede a GitHub o GitLab dall'app, si sceglie un progetto dall'elenco, si condivide quello che è solo sul computer e si invitano i colleghi. Sviluppata con servizi finti, da provare con quelli veri. L'accesso dal browser si accende quando Postilla è registrata presso i due servizi: fino ad allora serve una chiave personale.

Tra la tappa 3 e la 4 si aggiunge il blocco **Scrittura**: ricerca e sostituzione, gestione dei file, suggerimenti mentre si scrive.

## Dopo
- Modifiche degli altri mostrate a margine
- Varianti

## Prima prova con un'utente
Alla fine della tappa 3: modificare un articolo, salvare una versione, tornare al testo di prima.
