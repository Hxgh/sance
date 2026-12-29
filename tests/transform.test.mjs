import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");

function loadBuildTransformCss() {
  const src = readFileSync(join(root, "src/ui/dom.ts"), "utf8");
  const match = src.match(
    /export function buildTransformCss\(transform:\s*TransformState\):\s*string\s*\{([\s\S]*?)\n\}/,
  );
  assert.ok(match, "Could not locate buildTransformCss in src/ui/dom.ts");
  return new Function("transform", match[1]);
}

// 2x2 matrix helpers in screen coordinates (+X right, +Y down, clockwise positive).
function mulMat(a, b) {
  return [
    a[0] * b[0] + a[1] * b[2],
    a[0] * b[1] + a[1] * b[3],
    a[2] * b[0] + a[3] * b[2],
    a[2] * b[1] + a[3] * b[3],
  ];
}

function applyMat(m, [x, y]) {
  return [Math.round(m[0] * x + m[1] * y) || 0, Math.round(m[2] * x + m[3] * y) || 0];
}

function parseCssTransformMatrix(css) {
  const tokens = [...css.matchAll(/([a-zA-Z]+)\(([^)]+)\)/g)];
  assert.ok(tokens.length > 0, `Invalid CSS transform: ${css}`);
  // CSS applies transform functions right-to-left to column vectors: f1(f2(p)).
  let mat = [1, 0, 0, 1];
  for (const [, fn, rawVal] of tokens) {
    let step;
    if (fn === "scaleX") {
      const sx = Number(rawVal);
      step = [sx, 0, 0, 1];
    } else if (fn === "scaleY") {
      const sy = Number(rawVal);
      step = [1, 0, 0, sy];
    } else if (fn === "rotate") {
      assert.ok(rawVal.endsWith("deg"), `Expected deg unit in ${fn}(${rawVal})`);
      const rad = (Number(rawVal.slice(0, -3)) * Math.PI) / 180;
      const c = Math.cos(rad);
      const s = Math.sin(rad);
      step = [c, -s, s, c];
    } else {
      assert.fail(`Unexpected transform function: ${fn}`);
    }
    mat = mulMat(mat, step);
  }
  return mat;
}

// Mirrors src-tauri/src/core/frame.rs Raster::apply_transform: rotate first, then flip_x, then flip_y.
function rustApplyTransform([x, y], { rotation, flip_x, flip_y }) {
  let rx = x;
  let ry = y;
  switch (((rotation % 360) + 360) % 360) {
    case 90:
      [rx, ry] = [-ry, rx];
      break;
    case 180:
      [rx, ry] = [-rx, -ry];
      break;
    case 270:
      [rx, ry] = [ry, -rx];
      break;
    default:
      break;
  }
  if (flip_x) rx = -rx;
  if (flip_y) ry = -ry;
  return [rx || 0, ry || 0];
}

test("buildTransformCss emits scale before rotate (CSS right-to-left = rotate then flip)", () => {
  const buildTransformCss = loadBuildTransformCss();
  assert.equal(
    buildTransformCss({ rotation: 90, flip_x: true, flip_y: false }),
    "scaleX(-1) scaleY(1) rotate(90deg)",
  );
  assert.equal(
    buildTransformCss({ rotation: 270, flip_x: false, flip_y: true }),
    "scaleX(1) scaleY(-1) rotate(270deg)",
  );
  assert.equal(
    buildTransformCss({ rotation: 90, flip_x: true, flip_y: true }),
    "scaleX(-1) scaleY(-1) rotate(90deg)",
  );
  assert.equal(
    buildTransformCss({ rotation: Number.NaN, flip_x: false, flip_y: false }),
    "scaleX(1) scaleY(1) rotate(0deg)",
  );
});

test("buildTransformCss 2D matrix matches Rust Raster::apply_transform for all combinations", () => {
  const buildTransformCss = loadBuildTransformCss();
  const samplePoints = [
    [3, 1],
    [-2, 5],
    [1, -4],
  ];
  for (const rotation of [0, 90, 180, 270]) {
    for (const flip_x of [false, true]) {
      for (const flip_y of [false, true]) {
        const transform = { rotation, flip_x, flip_y };
        const css = buildTransformCss(transform);
        const mat = parseCssTransformMatrix(css);
        for (const pt of samplePoints) {
          assert.deepEqual(
            applyMat(mat, pt),
            rustApplyTransform(pt, transform),
            `Mismatch for ${JSON.stringify(transform)} (${css}) on point ${JSON.stringify(pt)}`,
          );
        }
      }
    }
  }
});