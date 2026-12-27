# Translations

ArchCommander uses the standard **gettext** format. English is the source language, written in the
code; every other language is one `.po` file in this folder, named after its code (`fr.po`,
`es.po`, `pt_BR.po`…). [Poedit](https://poedit.net), Lokalize, Weblate, Crowdin and most
translation tools open these files directly.

## Correct or add a language, without compiling

1. Copy an existing file, or `archcommander.pot` for a new language, to
   `~/.config/archcommander/lang/`, for example `~/.config/archcommander/lang/de.po`.
2. For a new language, fill in the `Language:` and `Plural-Forms:` lines of the header (Poedit does
   it for you), and translate the entry `name of this language`: it is the name shown in the settings.
3. Start ArchCommander again and choose the language in the settings (`Ctrl+,`), or try it once with
   `archcommander --lang de`.

The file does not have to be complete. A text it does not have comes from the built-in translation of
that language, otherwise from English.

## Share it

Put the file in this folder and open a pull request: it is compiled into the program, with nothing
else to change.

## Rules

- Keep the values in braces: `{}`, `{name}`, `{0}`. They may be moved. To change the order of several
  `{}`, number them: `{1}`, then `{0}`. A translation asking for a value the English text does not
  have is ignored, and reported.
- `{{` and `}}` stand for `{` and `}`.
- Entries marked `fuzzy` are not used.
- `1.2` and `1,234` are there for their separators: write them the way your language does.
- Dates are texts too: `{y}-{mo:02}-{d:02} {h:02}:{mi:02}` becomes `{d}/{mo}/{y} {h}:{mi}` in French.

## For developers

`tr!("Close")`, `tr!("Copy of {}", x)`, `trn!(n, "{n} item", "{n} items")`, and `tr_noop!("Close")` for
a constant, translated when shown with `tr(…)`. After changing a text, run `lang/update.sh` (needs
gettext), then translate what is new.
