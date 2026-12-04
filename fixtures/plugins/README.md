# Plugin fixtures (M8)

Small WordPress plugins written for the plugin-conversion tests: one per
licence class the licensing gate handles (E16c-08), and one per tier shape
the static inventory proposes (E16c-09). They're test data, not working
plugins; each is licensed as its header says. The proprietary one carries a
made-up EULA, and its licence-key code talks to a host under `.example`.

| Plugin | Licence class | Tier | Shape |
|---|---|---|---|
| `gpl-toc` | GPL | T1 | a shortcode, a content filter and a settings page (like Table of Contents Plus) |
| `hello-lyrics` | GPL | T1 | an admin notice (like Hello Dolly) |
| `mit-tables` | GPL-compatible | T2 | a custom table, a REST route, a cron job, email, and two hooks that are gaps |
| `pro-widgets` | proprietary (GPL header, EULA file: a conflict) | T2 | licence-key and update-server code, a remote service |
| `no-licence` | unknown | T1 | a filter, and nothing about its licence |
| `press-titles` | GPL | T1 | the oracle's reference plugin (E16c-11): a title filter, converted in `examples/modules/press-titles` |
