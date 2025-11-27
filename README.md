## about

A Cli tool to download pixiv resources, including illustrations and gifs.

## env var
```
PIXIV_COOKIE=
```

## deps

- ffmpeg 8.0 dynamic library (only `gif` feature enabled)
- pkgconf (only `gif` feature enabled)

## install

```sh
# full function
cargo install pixiv
# if you do not need to download gif
cargo install pixiv --no-default-features
```
