# cardsweep

A CLI to import marked SD cards into Immich, removing the originals after persistence. 

Also stacks brusts/raws from Sony a7 III cameras using the written metadata.

## Prerequisites

### exiftool

Metadata is read using `exiftool`, which must be in PATH. Debian provides `exiftool` through the `libimage-exiftool-perl` package.

```bash
sudo apt install libimage-exiftool-perl
```

### Immich API Key

Generate an API key via `User Settings` -> `API Keys` -> `New API Key`. The following permissions are required:

```
asset.read
asset.update
asset.upload

stack.create
stack.read
stack.update
```
