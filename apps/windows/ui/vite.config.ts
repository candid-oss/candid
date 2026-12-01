import { defineConfig } from 'vite';
import { fileURLToPath } from 'node:url';

const port = process.env.CANDID_WINDOWS_PREVIEW_PORT;
const proxy = port && /^[0-9]{1,5}$/.test(port) && Number(port) > 0 && Number(port) <= 65535
  ? { '/__candid_preview': 'http://127.0.0.1:' + port }
  : undefined;
const fromConfig = (path: string) => fileURLToPath(new URL(path, import.meta.url));

export default defineConfig({
  server: {
    host: '127.0.0.1',
    port: 1420,
    strictPort: true,
    proxy,
    fs: { allow: [
      fromConfig('./'),
      fromConfig('../../macos/Resources/Localizable.en.json'),
      fromConfig('../../../core/fixtures/context-tools/app-wire.json'),
    ] },
  },
});
