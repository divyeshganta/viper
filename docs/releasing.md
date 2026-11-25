# Releasing: signed updates and the mod store

Players' copies of VIper install a release only if its manifest is signed with the **release key**,
an Ed25519 key pair:

* the public keys are `keys/update.pub` (64 hex digits each, one per line), built into
  `viper-patch` and everything that links it; a document signed by any of them is accepted;
* the private key is 64 hex digits (the key seed) that **never** goes into the repository, a file
  in it, a commit, an issue or a log. `viper-release` reads it only from the `VIPER_SIGNING_KEY`
  environment variable.

Whoever holds the private key can ship code to every player, so keep it in a password manager or
an OS keychain and keep a backup on a drive that stays unplugged. Prefer signing on your own machine over giving the key to
CI: a CI job that holds the key runs every build script and action it uses with access to it.
The release workflow signs only when the `VIPER_SIGNING_KEY` secret exists; without it, sign the
two documents yourself (below) and upload the `.sig` files.

## The tool

```sh
cargo run -p viper-release -- keygen                     # once: new key pair (see below)
cargo run -p viper-release -- update-manifest --version 0.2.0 \
    --base-url https://github.com/blu3j4ne/viper/releases/download/v0.2.0 \
    --out dist/update-v1.toml dist/package                  # a folder laid out like an install
cargo run -p viper-release -- store-index --source store/mods.toml --tag v0.2.0 --out dist/store-v1.toml
VIPER_SIGNING_KEY=... cargo run -p viper-release -- sign dist/update-v1.toml dist/store-v1.toml
cargo run -p viper-release -- verify dist/update-v1.toml dist/store-v1.toml
```

`sign` refuses a key that isn't in `keys/update.pub`, and checks each document the way players'
copies will (kind, format, expiry, versions, https URLs, hashes, paths inside the install folder)
before writing `<file>.sig`.

## Expiry

Every document carries `expires` (180 days unless `--expires-days` says otherwise), and installed
copies refuse an expired one. Without it, anyone between a player and GitHub could keep serving an
old, validly signed manifest or store index forever, so the player would never see a new release or
a revoked mod. So, **before the latest release's documents expire**, even when there is nothing new:

```sh
cargo run -p viper-release -- renew dist/update-v1.toml dist/store-v1.toml
VIPER_SIGNING_KEY=... cargo run -p viper-release -- sign dist/update-v1.toml dist/store-v1.toml
```

and replace the four assets on the latest release. If they do expire, installed copies keep
working; they just install nothing until fresh documents are up.

## A release

1. Set `version` in the root `Cargo.toml` to the new version; it is what installed copies compare
   against, and only a higher version is installed.
2. Build the package (`./build.sh`), lay it out as it is installed (the game folder: the program,
   `viper.toml`, `README.txt`, licenses, `mods/viper_trainer.dll`, ...), and write `update-v1.toml`
   for it with `--base-url` pointing at the release's download folder.
3. Write `store-v1.toml` from `store/mods.toml`, then sign both.
4. Publish the release with **every package file as its own asset** (assets are flat: the file name
   is the asset name, so two package files may not share a name), plus `update-v1.toml`,
   `update-v1.toml.sig`, `store-v1.toml`, `store-v1.toml.sig`, and the zip for first installs.

Installed copies read `releases/latest/download/update-v1.toml` and `.../store-v1.toml`, so the newest
release must always carry both. In `update-v1.toml`, `viper.toml` is marked `keep` (only written when
missing) and files under `mods/` are `optional` (only updated where the player still has them).

## Changing the store between releases

Edit `store/mods.toml`, write and sign a new `store-v1.toml` (its `serial` is the current time, so it is
newer than any before), and replace the two assets on the latest release.

## Withdrawing a mod

If a listed mod turns out to be malicious or badly broken, remove its entry and add its SHA-256 to
`store/mods.toml`, then publish the store index as above:

```toml
[[revoked]]
sha256 = "..."
reason = "what it does wrong, in a few words"
```

Every installed copy that reads the index moves any DLL with that hash out of its `mods` folder
(to `mods/.disabled/`) and shows the reason. Keep revoked entries in the list for good.

## Withdrawing a release

Releases are never downgraded, so a bad release is fixed by publishing a newer one. Each update
keeps the program it replaced as `viper.previous.exe`; players can run that until the fix is out.
A new `viper.exe` is only installed after it passed `viper.exe --self-test`, reporting exactly the
manifest's version, so a release whose program can't start can't be installed.

## Changing the document format

The format number is in the file name (`update-v1.toml`). If the format must change, keep publishing
`update-v1.toml` alongside `update-v2.toml`, describing a release whose updater reads v2, so copies
with the old updater get to the new one through it.

## Rotating the key

1. Generate the new key (`keygen --public new.pub`) and append its line to `keys/update.pub`.
2. Ship a release with both keys built in, signed with the old one (or with both:
   `VIPER_SIGNING_KEY=old,new` writes one signature line per key).
3. Once players have had time to update through it, remove the old line and sign with the new key
   only. Copies older than step 2 must update through that release first, so keep its manifest
   around (renewed) for a while.

If a private key is ever exposed, do this at once and say so in the release notes: until a player
has a release without the exposed key, whoever has it can sign updates for that player.
