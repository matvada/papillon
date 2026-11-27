<div align="center">

<img src="docs/icon.png" width="128" alt="Icona di Papillon">

# Papillon

**Il maggiordomo che tiene in ordine il tuo Mac.** Gratis, open source, scritto in Rust, tutto in italiano.

Elimina i file inutili, trova file grandi e dimenticati e duplicati, disinstalla le app con tutti i loro residui, pulisce i browser sito per sito, controlla batteria e SSD. E dalla barra dei menu un papillon apre il cruscotto del Mac, come quello di CleanMyMac, ma senza abbonamento.

![Papillon](docs/papillon-home.png)

</div>

## Cosa fa

| | |
|---|---|
| **Scansione rapida** | Un clic trova cache, log, residui di compilazione e Cestino, con un riepilogo per categoria. |
| **File inutili** | Ogni categoria e ogni file da rivedere prima di pulire, con caselle singole. Include le cache per sviluppatori (Xcode, npm, Gradle) e dei modelli di IA (Hugging Face, PyTorch). |
| **File grandi e vecchi** | I file pesanti della cartella Inizio, divisi per tipo, con il filtro "non aperti da un anno". |
| **Duplicati** | Copie identiche (stessa dimensione e stesso contenuto) in Scrivania, Documenti, Download, Immagini, Filmati e Musica. Una copia resta sempre. |
| **Disinstallazione** | Ogni app con icona, versione, ultima apertura e dimensione reale compresi i file di supporto. |
| **Pulizia browser** | Per Chrome, Brave, Edge, Arc, Vivaldi, Opera e Chromium: modelli di IA scaricati, dati dei siti per profilo e cache. Password, cookie, cronologia e accessi non vengono mai toccati. |
| **Avvio automatico** | Gli aiutanti in background, con gli orfani la cui app non c'è più. |
| **Salute del Mac** | Capacità massima e condizione della batteria, salute dell'SSD, dati di sistema. Tutto da macOS, niente stime. |
| **Cruscotto nella barra dei menu** | Facoltativo. Il papillon nella barra apre un pannello con disco, memoria, CPU, batteria, rete e Cestino, lo stato del Mac e i pulsanti per agire. Si attiva da Salute del Mac. |

## Installazione

1. Scarica `Papillon-x.y.z.zip` dalle [Release](https://github.com/matvada/papillon/releases/latest), decomprimilo e sposta **Papillon** in **Applicazioni**.
2. L'app non è notarizzata da Apple, quindi al primo avvio macOS la blocca: aprila una volta, poi **Impostazioni di Sistema › Privacy e sicurezza › Apri comunque**. In alternativa, nel Terminale: `xattr -dr com.apple.quarantine /Applications/Papillon.app`
3. Attiva Papillon in **Impostazioni di Sistema › Privacy e sicurezza › Accesso completo al disco**, poi riaprilo.

## Compilare da sé

Serve Rust (`curl https://sh.rustup.rs -sSf | sh`) e gli strumenti da riga di comando di Xcode (`xcode-select --install`).

```sh
./bundle.sh              # dist/Papillon.app per questo Mac
UNIVERSAL=1 ZIP=1 ./bundle.sh   # Apple Silicon + Intel, con lo zip
```

Oppure da GitHub: **Actions › Release › Run workflow** compila l'app su un Mac di GitHub e la lascia da scaricare; con un tag `v1.2.3` pubblica anche la release.

## Sicurezza

Papillon non tocca password, cookie, cronologia, email o dati delle app, e i dati di un sito vengono rimossi solo se spunti quel sito. Quasi tutto va nel Cestino, da cui si può recuperare. L'unica richiesta di rete è il controllo, all'avvio, di una versione nuova su GitHub; per disattivarlo crea un file vuoto in `~/Library/Application Support/Papillon/no-update-check`.

## Crediti

Papillon è derivato da [MacSweep](https://github.com/nihal4/macsweep) di S. M. Nihal Ahmed, rilasciato con licenza MIT (vedi [LICENSE](LICENSE)). Icone dell'interfaccia: [Phosphor](https://phosphoricons.com) (MIT).
