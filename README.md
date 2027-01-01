# RustDrop

Trimite și primește fișiere prin AirDrop între Windows și iPhone.

- **Send to → RustDrop** din Explorer, sau tragi fișierele în fereastră.
- **Iconiță lângă ceas**: un clic deschide fereastra cu butonul de pornire.
- **Nimic nu se primește fără acordul tău.** Fișierele ajung în Downloads.

## De ce ai nevoie

Windows 11 și [nekodrop](https://github.com/zheznanohana/nekodrop) 3.9.4 instalat, cu o placă Wi-Fi pe care o suportă.
RustDrop este interfața; partea radio (AWDL) și motorul AirDrop sunt ale nekodrop (GPL-2.0), folosite ca programe separate.
În nekodrop, închide fereastra lui din iconiță, altfel PC-ul apare de două ori pe iPhone.

## Ce se întâmplă cu internetul

1. La pornire, RustDrop cere nekodrop să țină Wi-Fi-ul și AirDrop-ul pe aceeași placă. Internetul se întrerupe scurt la pornire și la oprire, nu și în timpul transferului.
2. Dacă rețeaua nu se poate reconecta așa, trece singur pe planul B: internetul e oprit doar cât durează un transfer, apoi RustDrop se oprește singur. Dacă nu se trimite nimic, se oprește după 2 minute.
3. Dacă internetul cade mai mult de 30 de secunde cât e pornit, dă placa înapoi lui Windows.

## Instalare

```powershell
cargo build --release
.\target\release\rustdrop.exe --install
```

`--install` copiază programul în `%LOCALAPPDATA%\Programs\RustDrop` și adaugă scurtăturile. `--uninstall` scoate scurtăturile.

## Teste

`cargo test` verifică logica. `cargo test -- --include-ignored` face și un transfer real între două motoare nekodrop, fără radio.
