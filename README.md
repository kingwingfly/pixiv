## about

A Cli tool to download pixiv resources, including illustrations and gifs.

## env var

```
PIXIV_COOKIE=
```

## dev-deps

- ffmpeg 8.0 dynamic library (only needed when `gif` feature enabled)
- pkgconf (only needed when `gif` feature enabled)

## install

(Not published yet)

```sh
# full function
cargo install pixiv
# if you do not need to download gif
cargo install pixiv --no-default-features
```
