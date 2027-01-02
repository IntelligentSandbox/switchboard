# xterm.js

Draws the terminals on the page. These are the published npm files. Do not edit them.

| File | From |
|---|---|
| `xterm.js` | `@xterm/xterm` 6.0.0, `lib/xterm.mjs` |
| `xterm.css` | `@xterm/xterm` 6.0.0, `css/xterm.css` |
| `xterm-webgl.js` | `@xterm/addon-webgl` 0.19.0, `lib/addon-webgl.mjs` |

The only difference is that the last line of each script, `//# sourceMappingURL=…`, is removed, because it names a file that is not here.

To update, run `npm pack @xterm/xterm@<version> @xterm/addon-webgl@<version>`, unpack both, copy these files and the licenses, remove those two lines, and change the versions above. Then check a terminal in the browser: `ui/terminal.js` works around how xterm.js adds its styles.

The readable source is at https://github.com/xtermjs/xterm.js.
