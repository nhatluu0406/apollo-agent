# Reviewed license texts

Texts that `scripts/third_party_notices.py` reproduces for shipped crates whose package carries no license file. Each file is verbatim.

| File | Applies to | Source |
| --- | --- | --- |
| `MPL-2.0.txt` | `selectors` 0.41.0 (declares `MPL-2.0`, ships no text) | The `LICENSE` of `cssparser` 0.38.0 from crates.io, the unmodified MPL 2.0 |
| `webview2-rs-LICENSE.txt` | `webview2-com`, `webview2-com-sys` 0.39.1 (declare `MIT`) | `LICENSE` on the `main` branch of `wravery/webview2-rs`, read 2026-12-25. The release tag was not readable |
| `Microsoft.Web.WebView2-LICENSE.txt` | `WebView2LoaderStatic.lib`, statically linked into `apollo.exe` by `webview2-com-sys` | nuget.org license page of `Microsoft.Web.WebView2` 1.0.3800.47, the version `main` of `webview2-rs` pins, read 2026-12-25 |

Open: confirm the WebView2 SDK version that `webview2-com-sys` 0.39.1 bundles and that its license matches this text.
