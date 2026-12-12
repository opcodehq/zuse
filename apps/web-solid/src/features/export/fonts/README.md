# Fonts for the PDF export

`NotoSansSC-Subset.otf` sets Chinese and Japanese text in the PDF, because Roboto has no such glyphs. It is loaded only
when a chat has such text. Noto Sans SC is licensed under the SIL Open Font License 1.1 (`NotoSansSC-OFL.txt`).

It is Noto Sans SC Regular from https://github.com/notofonts/noto-cjk (`Sans/SubsetOTF/SC/NotoSansSC-Regular.otf`),
cut with fontTools to these characters, which is about 9,600 of them and 2 MB:

- every GB2312 character (common Simplified Chinese, and the kana and symbols GB2312 holds)
- the Big5 level 1 characters (common Traditional Chinese)
- CJK punctuation (U+3000-U+30FF) and full-width forms (U+FF01-U+FF5E)

```sh
pyftsubset NotoSansSC-Regular.otf --unicodes-file=unicodes.txt --layout-features= --no-hinting \
  --desubroutinize --drop-tables+=DSIG --name-IDs='*' --output-file=NotoSansSC-Subset.otf
```

Korean, rare characters and the Chinese of other regional forms print as gaps.
