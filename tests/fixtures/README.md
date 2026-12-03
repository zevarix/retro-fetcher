# 7z test fixtures

These archives contain original synthetic test bytes. They were generated with
7-Zip 26.00 and have no collection data.

- `solid-members.7z` uses LZMA2 and a single solid block. The member
  `a-extra.rom` consists of 128 KiB of lowercase `x`, `b-mismatch.rom` contains
  `wrong bytes`, and `c-good.rom` contains `hello world`. None has a newline.
- `ambiguous-members.7z` uses non-solid LZMA2. Both `first/c-good.rom` and
  `second/c-good.rom` contain `hello world`. It also contains `empty.rom`.
- `encrypted-header.7z` and `encrypted-member.7z` store `c-good.rom` using
  LZMA2 with the test password `fixture-password`. Only the former also encrypts
  the archive header.
- `ppmd-member.7z` stores `c-good.rom` using PPMd, which is excluded from the
  reader's codec configuration.
- `zip-member.7z` uses LZMA2 and contains `nested/game.zip`. The ZIP stores
  `c-good.rom` with `hello world` and a 1980-01-01 timestamp. It was created
  with Python's `zipfile.ZipInfo` and `ZipFile.writestr`.

The compression flags for the fixtures, in order, are
`-m0=LZMA2 -ms=on`, `-m0=LZMA2 -ms=off`,
`-m0=LZMA2 -pfixture-password -mhe=on`,
`-m0=LZMA2 -pfixture-password -mhe=off`, `-m0=PPMd`, and `-m0=LZMA2`.
Use `7zz a -t7z -mtm=off -mta=off -mtc=off` with those flags and the listed
entries to regenerate them. The encrypted archives use random salts.
