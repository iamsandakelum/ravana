# Ravana

Runs your own Xbox Series dump of GTA VI (build 1.0.2.1) natively on Windows.

No game files are included. You need your own copy. Ravana never writes into
the game folder; its caches, saves and logs go to `%LOCALAPPDATA%\Ravana`.

## Build

```powershell
cargo build --release -p ravana
.\target\release\ravana.exe --game-dir 'E:\Path\To\Dump' doctor
```

`cargo xtask ci` runs all checks. `cargo xtask install-hooks` enables the
pre-commit hook.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
