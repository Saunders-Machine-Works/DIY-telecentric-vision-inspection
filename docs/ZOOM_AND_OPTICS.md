# Zoom: optical vs digital

## What this rig has

- **Optics: fixed magnification.** The telecentric lens images about 30.1 um of the part onto each
  sensor pixel (2448 x 2048 px, a field of about 74 x 62 mm). There is no optical zoom, and that is
  deliberate: a telecentric lens keeps the same magnification and field of view at any part
  distance, which is what makes silhouette measurement trustworthy. Zoom lenses trade that away
  (moving elements, magnification error per zoom setting) and resolve less than a fixed lens of
  similar cost (Edmund Optics, "Imaging Lens Selection Guide" and "Advantages of Telecentricity").
- **Software: digital zoom only.** Zooming in the app magnifies pixels the sensor already
  recorded. It **never adds measurement resolution** and never changes a measurement: every
  measurement uses the full-resolution 8-frame mean, whatever the view shows. The edge finder
  already locates edges to about 0.02 px (0.5 um repeatability), far finer than anything visible
  on screen.

## What digital zoom is for here

Aiming (placing the scan window), inspecting an edge (dirt, a burr, a chipped tooth, a fringe from
stray light), and checking individual pixel values (saturation, background level). The app
follows these practices:

| Practice | How the app does it |
|---|---|
| Zoom about the pointer, not the corner or centre | Pinch, wheel, keys and the zoom box keep the point under the pointer fixed (`view.rs`, tested) |
| A defined 1:1 | 100 % = one sensor pixel per *physical* screen pixel (correct on Retina) |
| No invented detail | Smooth (linear) drawing until a sensor pixel is 2 screen pixels wide, then sharp squares (nearest neighbour); a pixel grid from 12 screen pixels; mipmaps when shrunk so a thread's pitch does not alias |
| Overlays on the right pixel | Pixel *i* is centred on coordinate *i*, as in the edge finder, so edge points and the scan window sit on the pixels they came from at any zoom |
| Show real data when magnified | Live view switches from half-size to full-resolution frames past 100 % (back below 80 %) |
| Discrete steps plus continuous gestures | +/- step through 1/16 ... 1 ... 64x; pinch and wheel are continuous; Reset fits the image |
| Readout | x, y (full-resolution pixel) and gray level under the pointer, marked "(2x2)" when the live frame is half-size |
| Can't get lost | The image cannot be panned past the centre of the view; Reset or double-click fits |

## If more optical magnification is ever needed

Swap to a higher-magnification telecentric lens (e.g. 0.5x instead of the current ~0.11x on this
3.45 um sensor). The field of view shrinks in proportion (a 0.5x lens sees about 17 x 14 mm),
so larger parts would no longer fit, depth of field drops sharply, and **the reticle calibration
must be redone** for that lens. The software would need one calibration file per lens; nothing
else changes. For parts up to about 1/2 in, the present lens already resolves well below the
+/-0.0005 in tolerance, so this is not needed for the current work.

## Controls

| Action | Trackpad / mouse | Keys / toolbar |
|---|---|---|
| Zoom | Pinch; mouse wheel; Cmd-scroll | + / - (with or without Cmd), toolbar - / + |
| One sensor pixel per screen pixel | | 1, toolbar 1:1 |
| Fit the whole image | Double-click | 0, toolbar Reset |
| Zoom to a box | Toolbar "Zoom to box", then drag (a click zooms one step) | Z, then drag; Esc cancels |
| Pan | Two-finger scroll; right- or middle-drag | |
| Scan window | Left-drag | |

Known limits: between 2x and about 6x, non-integer zooms (after a pinch or zoom box) draw sensor
pixels alternately n and n+1 screen pixels wide; the +/- steps are whole numbers there.
No mm readout under the pointer yet.

Sources: Edmund Optics, [Imaging Lens Selection Guide](https://www.edmundoptics.com/knowledge-center/application-notes/imaging/imaging-lens-selection-guide/)
and [Advantages of Telecentricity](https://www.edmundoptics.com/knowledge-center/application-notes/imaging/advantages-of-telecentricity/);
GNOME HIG [image zoom pattern](https://wiki.gnome.org/Design/HIG/Planning/ImageZoomExamplePattern) (zoom about the pointer).
