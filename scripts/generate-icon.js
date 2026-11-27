/**
 * Генератор фирменной иконки в стиле VK Музыки (.ico и .png) на чистом Node.js.
 * Формирует полноценный Windows PE-совместимый .ico:
 *  - 16x16, 24x24, 32x32, 48x48, 64x64, 128x128 в стандартном формате 32-bit BGRA DIB (BITMAPINFOHEADER + AND mask)
 *  - 256x256 в формате PNG высокой четкости
 * Это гарантирует корректное отображение иконки на .exe файле во всех режимах Проводника Windows, на Панели задач и Рабочем столе.
 */
const fs = require('fs');
const path = require('path');
const zlib = require('zlib');

const ASSETS_DIR = path.join(__dirname, '..', 'assets');

const crcTable = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) {
      c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    }
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) {
    c = crcTable[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

function makeChunk(type, data) {
  const typeBuf = Buffer.from(type, 'ascii');
  const lenBuf = Buffer.alloc(4);
  lenBuf.writeUInt32BE(data.length, 0);
  const crcInput = Buffer.concat([typeBuf, data]);
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE(crc32(crcInput), 0);
  return Buffer.concat([lenBuf, typeBuf, data, crcBuf]);
}

function encodePNG(width, height, rgba) {
  const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = 6;
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const stride = width * 4 + 1;
  const raw = Buffer.alloc(stride * height);
  for (let y = 0; y < height; y++) {
    raw[y * stride] = 0;
    rgba.copy(raw, y * stride + 1, y * width * 4, (y + 1) * width * 4);
  }

  const compressed = zlib.deflateSync(raw, { level: 9 });
  return Buffer.concat([
    signature,
    makeChunk('IHDR', ihdr),
    makeChunk('IDAT', compressed),
    makeChunk('IEND', Buffer.alloc(0))
  ]);
}

/**
 * Кодирует кадр иконки в классический 32-bit BGRA DIB (BITMAPINFOHEADER) для Windows .ico / rcedit / resedit.
 */
function encodeBMPForICO(size, rgba) {
  const headerSize = 40;
  const xorRowBytes = size * 4;
  const xorSize = xorRowBytes * size;
  const andRowBytes = Math.ceil(size / 32) * 4;
  const andSize = andRowBytes * size;

  const buf = Buffer.alloc(headerSize + xorSize + andSize, 0);

  // BITMAPINFOHEADER
  buf.writeUInt32LE(headerSize, 0);     // biSize
  buf.writeInt32LE(size, 4);            // biWidth
  buf.writeInt32LE(size * 2, 8);        // biHeight (удвоенная высота по спецификации ICO)
  buf.writeUInt16LE(1, 12);             // biPlanes
  buf.writeUInt16LE(32, 14);            // biBitCount (32-bit BGRA)
  buf.writeUInt32LE(0, 16);             // biCompression (BI_RGB)
  buf.writeUInt32LE(xorSize + andSize, 20);

  // XOR-маска (пиксели BGRA снизу вверх) и AND-маска прозрачности
  const andOffset = headerSize + xorSize;
  for (let y = 0; y < size; y++) {
    const srcY = size - 1 - y; // снизу вверх
    const dstXorRow = headerSize + y * xorRowBytes;
    const dstAndRow = andOffset + y * andRowBytes;

    for (let x = 0; x < size; x++) {
      const srcIdx = (srcY * size + x) * 4;
      const r = rgba[srcIdx];
      const g = rgba[srcIdx + 1];
      const b = rgba[srcIdx + 2];
      const a = rgba[srcIdx + 3];

      const dstIdx = dstXorRow + x * 4;
      buf[dstIdx] = b;
      buf[dstIdx + 1] = g;
      buf[dstIdx + 2] = r;
      buf[dstIdx + 3] = a;

      if (a === 0) {
        const byteIndex = dstAndRow + (x >> 3);
        const bitIndex = 7 - (x & 7);
        buf[byteIndex] |= (1 << bitIndex);
      }
    }
  }

  return buf;
}

function clamp(v, min, max) {
  return v < min ? min : v > max ? max : v;
}

function smoothstep(edge0, edge1, x) {
  const t = clamp((x - edge0) / (edge1 - edge0), 0, 1);
  return t * t * (3 - 2 * t);
}

function sdRoundedBox(px, py, bx, by, r) {
  const qx = Math.abs(px) - bx + r;
  const qy = Math.abs(py) - by + r;
  const outDist = Math.hypot(Math.max(qx, 0), Math.max(qy, 0));
  const inDist = Math.min(Math.max(qx, qy), 0);
  return outDist + inDist - r;
}

function sdCapsuleY(px, py, cx, halfH, radius) {
  const dx = px - cx;
  const dy = Math.abs(py) - halfH;
  return Math.hypot(dx, Math.max(dy, 0)) - radius;
}

/**
 * Рисует фирменную иконку VK Музыки:
 * Сочный градиентный скругленный квадрат (VK Blue -> Electric Purple -> Hot Pink/Magenta)
 * и 5 белых звуковых волн эквалайзера VK Музыки по центру.
 */
function sampleVkMusicPixel(nx, ny, aa) {
  const boxDist = sdRoundedBox(nx, ny, 0.92, 0.92, 0.43);
  const bgAlpha = 1 - smoothstep(-aa, aa, boxDist);
  if (bgAlpha <= 0.001) {
    return [0, 0, 0, 0];
  }

  // Фирменный диагональный и радиальный mesh-градиент VK Музыки:
  // Левый верх: яркий синий ВК (#0077FF)
  // Центр: насыщенный фиолетовый (#8F2BFF)
  // Правый низ / правый край: фирменный малиново-розовый VK Музыки (#FF2A85 / #FF4D94)
  const diag = clamp((nx * 0.72 + ny * 0.68 + 1.0) * 0.5, 0, 1);

  let r, g, b;
  if (diag < 0.5) {
    const k = diag * 2.0;
    r = 0 * (1 - k) + 142 * k;
    g = 119 * (1 - k) + 45 * k;
    b = 255 * (1 - k) + 255 * k;
  } else {
    const k = (diag - 0.5) * 2.0;
    r = 142 * (1 - k) + 255 * k;
    g = 45 * (1 - k) + 42 * k;
    b = 255 * (1 - k) + 138 * k;
  }

  // Дополнительный мягкий кораллово-неоновый блик в правом верхнем углу как на оригинальном значке VK Музыки
  const warmGlow = Math.exp(-((nx - 0.48) ** 2 + (ny + 0.35) ** 2) * 1.65);
  r = r * (1 - warmGlow * 0.45) + 255 * (warmGlow * 0.45);
  g = g * (1 - warmGlow * 0.45) + 78 * (warmGlow * 0.45);
  b = b * (1 - warmGlow * 0.45) + 175 * (warmGlow * 0.45);

  // Легкий глянец сверху
  const topHighlight = Math.max(0, -ny) * 0.14;
  r += topHighlight * 180;
  g += topHighlight * 180;
  b += topHighlight * 220;

  // 5 фирменных звуковых капсул VK Музыки (короткая - средняя - высокая - средняя - короткая)
  const barR = 0.068;
  const d1 = sdCapsuleY(nx, ny, -0.44, 0.13, barR);
  const d2 = sdCapsuleY(nx, ny, -0.22, 0.28, barR);
  const d3 = sdCapsuleY(nx, ny, 0.00, 0.43, barR);
  const d4 = sdCapsuleY(nx, ny, 0.22, 0.26, barR);
  const d5 = sdCapsuleY(nx, ny, 0.44, 0.12, barR);

  const waveDist = Math.min(d1, d2, d3, d4, d5);
  const waveAlpha = 1 - smoothstep(-aa * 1.05, aa * 1.05, waveDist);

  // Мягкая тень под белой звуковой волной для контраста на малых размерах
  const shadowDist = Math.min(
    sdCapsuleY(nx, ny - 0.035, -0.44, 0.13, barR * 1.12),
    sdCapsuleY(nx, ny - 0.035, -0.22, 0.28, barR * 1.12),
    sdCapsuleY(nx, ny - 0.035, 0.00, 0.43, barR * 1.12),
    sdCapsuleY(nx, ny - 0.035, 0.22, 0.26, barR * 1.12),
    sdCapsuleY(nx, ny - 0.035, 0.44, 0.12, barR * 1.12)
  );
  const shadowAlpha = (1 - smoothstep(-0.06, 0.11, shadowDist)) * 0.24;

  r *= (1 - shadowAlpha);
  g *= (1 - shadowAlpha);
  b *= (1 - shadowAlpha);

  // Чистый белый знак волны поверх градиента
  r = r * (1 - waveAlpha) + 255 * waveAlpha;
  g = g * (1 - waveAlpha) + 255 * waveAlpha;
  b = b * (1 - waveAlpha) + 255 * waveAlpha;

  return [
    clamp(Math.round(r), 0, 255),
    clamp(Math.round(g), 0, 255),
    clamp(Math.round(b), 0, 255),
    clamp(Math.round(bgAlpha * 255), 0, 255)
  ];
}

function renderIconRGBA(size) {
  const buf = Buffer.alloc(size * size * 4);
  // 2x2 суперсэмплинг для идеально гладких краев на малых размерах (16px, 24px, 32px)
  const sub = size <= 64 ? 2 : 1;
  const aa = 1.35 / size;

  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      let sr = 0, sg = 0, sb = 0, sa = 0;
      for (let sy = 0; sy < sub; sy++) {
        for (let sx = 0; sx < sub; sx++) {
          const px = x + (sx + 0.5) / sub;
          const py = y + (sy + 0.5) / sub;
          const nx = (px / size) * 2 - 1;
          const ny = (py / size) * 2 - 1;
          const [r, g, b, a] = sampleVkMusicPixel(nx, ny, aa);
          sr += r;
          sg += g;
          sb += b;
          sa += a;
        }
      }
      const total = sub * sub;
      const idx = (y * size + x) * 4;
      buf[idx] = Math.round(sr / total);
      buf[idx + 1] = Math.round(sg / total);
      buf[idx + 2] = Math.round(sb / total);
      buf[idx + 3] = Math.round(sa / total);
    }
  }
  return buf;
}

function buildICO(frames) {
  const count = frames.length;
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2); // 1 = ICO
  header.writeUInt16LE(count, 4);

  const dirSize = count * 16;
  const dir = Buffer.alloc(dirSize);
  let dataOffset = 6 + dirSize;

  frames.forEach((entry, i) => {
    const pos = i * 16;
    dir[pos] = entry.size >= 256 ? 0 : entry.size;
    dir[pos + 1] = entry.size >= 256 ? 0 : entry.size;
    dir[pos + 2] = 0;
    dir[pos + 3] = 0;
    dir.writeUInt16LE(1, pos + 4);  // planes
    dir.writeUInt16LE(32, pos + 6); // 32 bpp
    dir.writeUInt32LE(entry.data.length, pos + 8);
    dir.writeUInt32LE(dataOffset, pos + 12);
    dataOffset += entry.data.length;
  });

  return Buffer.concat([header, dir, ...frames.map((e) => e.data)]);
}

function generateAllIcons(force = true) {
  fs.mkdirSync(ASSETS_DIR, { recursive: true });
  const icoPath = path.join(ASSETS_DIR, 'icon.ico');
  const pngPath = path.join(ASSETS_DIR, 'icon.png');
  const trayPath = path.join(ASSETS_DIR, 'tray.png');

  if (!force && fs.existsSync(icoPath) && fs.existsSync(pngPath) && fs.existsSync(trayPath)) {
    return;
  }

  const rgba256 = renderIconRGBA(256);
  const png256 = encodePNG(256, 256, rgba256);
  const png32 = encodePNG(32, 32, renderIconRGBA(32));

  // Стандартный набор размеров Windows: DIB для 16..128 и PNG для 256
  const bmpSizes = [16, 24, 32, 48, 64, 128];
  const icoFrames = [
    ...bmpSizes.map((size) => ({
      size,
      data: encodeBMPForICO(size, renderIconRGBA(size))
    })),
    { size: 256, data: png256 }
  ];

  fs.writeFileSync(icoPath, buildICO(icoFrames));
  fs.writeFileSync(pngPath, png256);
  fs.writeFileSync(trayPath, png32);
  console.log('[icons] Сгенерирована фирменная иконка VK Музыки (DIB+PNG ICO): assets/icon.ico');
}

if (require.main === module) {
  generateAllIcons(true);
}

module.exports = { generateAllIcons };
