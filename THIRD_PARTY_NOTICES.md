# Third-party notices

## VoltAgent / awesome-design-md

The design guidance in [`docs/DESIGN.md`](docs/DESIGN.md) is adapted for a native
Windows desktop application from:

- Project: [VoltAgent/awesome-design-md](https://github.com/VoltAgent/awesome-design-md)
- Reference: [Linear DESIGN.md](https://github.com/VoltAgent/awesome-design-md/blob/main/design-md/linear.app/DESIGN.md)
- License: MIT
- Copyright (c) 2026 VoltAgent

The adaptation includes structure, design principles, and visual tokens derived
from that reference. Marketing-only guidance and the original product screenshots
are not included. The adapted project-specific implementation is maintained in
this repository.

### MIT License

Copyright (c) 2026 VoltAgent

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Windows fonts

Segoe UI and Segoe UI Semibold are products of Microsoft and remain subject to
Microsoft's font license and Windows installation terms. Mihomo Dock reads these
fonts from the user's installed Windows font directory into process memory at
runtime for text rendering. The font files are not modified, bundled with the
application, or redistributed.

## Vendored tray-icon patch

`vendor/tray-icon-0.28.0` retains its upstream notices:

- `LICENSE-APACHE`
- `LICENSE-MIT`
- `LICENSE.spdx`

The local patch restores `NIF_GUID` in tooltip updates so Windows associates the
update with the same stable tray-icon identity.
