import { spawn } from 'node:child_process';
import { mkdtemp, realpath, rm } from 'node:fs/promises';
import { createServer, request } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const { values } = parseArgs({
  options: { 'core-bin': { type: 'string' }, port: { type: 'string', default: '1420' } },
});
const uiDir = fileURLToPath(new URL('../ui/', import.meta.url));
const repository = fileURLToPath(new URL('../../../', import.meta.url));
const binary = resolve(values['core-bin'] ?? process.env.CANDID_WINDOWS_CORE_BIN
  ?? join(repository, 'core/target/debug/candid'));
const port = Number(values.port);
if (!Number.isInteger(port) || port < 1024 || port > 65535) {
  throw new Error('Choose a valid unprivileged preview port.');
}
const origin = `http://127.0.0.1:${port}`;
const scratch = await mkdtemp(join(tmpdir(), 'cw-'));
const library = join(scratch, 'library');
const runDirectory = join(scratch, 'run');
const socket = join(scratch, 'c.sock');
const maxResponse = 16 * 1024 * 1024;
let stopping = false;
let core;
let vite;
let bridge;

function stopChild(child) {
  if (!child || !child.pid || child.exitCode !== null || child.signalCode !== null) return Promise.resolve();
  return new Promise((done) => {
    child.once('exit', done);
    child.kill('SIGTERM');
  });
}

async function shutdown(exitCode) {
  if (stopping) return;
  stopping = true;
  bridge?.close();
  await Promise.all([stopChild(vite), stopChild(core)]);
  await rm(scratch, { recursive: true, force: true });
  process.exitCode = exitCode;
}

function callCore(method, path, body) {
  const bytes = body == null ? Buffer.alloc(0) : Buffer.from(JSON.stringify(body));
  return new Promise((done, fail) => {
    const call = request({
      socketPath: socket, path, method, agent: false,
      headers: { 'Content-Type': 'application/json', 'Content-Length': bytes.length },
    }, (reply) => {
      const chunks = [];
      let size = 0;
      reply.on('data', (chunk) => {
        size += chunk.length;
        if (size > maxResponse) reply.destroy(new Error('Core response is too large.'));
        else chunks.push(chunk);
      });
      reply.on('error', fail);
      reply.on('end', () => {
        try {
          done({ status: reply.statusCode, body: JSON.parse(Buffer.concat(chunks)) });
        } catch (error) {
          fail(error);
        }
      });
    });
    call.on('error', fail);
    call.setTimeout(6000, () => call.destroy(new Error('Core request timed out.')));
    call.end(bytes);
  });
}

async function seed() {
  const deadline = Date.now() + 8000;
  for (;;) {
    try {
      const health = await callCore('GET', '/health');
      if (health.status === 200) {
        if (await realpath(health.body.root) !== await realpath(library)
          || health.body.parent_pid !== process.pid) {
          throw new Error('The core does not own this isolated preview library.');
        }
        break;
      }
    } catch (error) {
      if (error.code !== 'ENOENT' && error.code !== 'ECONNREFUSED') throw error;
    }
    if (Date.now() > deadline || core.exitCode !== null) throw new Error('Isolated core did not start.');
    await delay(100);
  }
  const { body: source } = await callCore('POST', '/local/sources', {
    kind: 'manual',
    display_name: 'SYNTHETIC Windows preview',
    policy: {
      version: 1, store_text: true, store_media: false, agent_visible: false,
      exclude: { apps: [], threads: [], patterns: [] },
    },
  });
  if (!source.source_id) throw new Error('Could not register the synthetic source.');
  const end = Date.now() - 20 * 60_000;
  const { status } = await callCore('POST', '/local/ingest', {
    source_id: source.source_id,
    events: [
      { source_key: 'fixture-current', kind: 'app.focus', actor: 'self',
        start_ms: end - 120_000, end_ms: end, app_bundle_id: 'fixture.windows.editor',
        title: 'SYNTHETIC 项目交接',
        text: [{ field: 'body', content: 'SYNTHETIC 项目交接记录，用来检查来源和时间是否可以从界面读回。' }] },
    ],
  });
  if (status !== 200) throw new Error('Could not ingest the synthetic source.');
}

function validCall({ path, method }) {
  if (typeof path !== 'string') return false;
  const route = path.split('?')[0];
  return path.length <= 2048
    && ['GET', 'POST'].includes(method)
    && (path.startsWith('/local/') || path.startsWith('/v1/') || path === '/health')
    && !/[\s\\]/u.test(path) && !path.includes('//')
    && !route.includes('%') && route !== '/local/events'
    && !route.split('/').some((part) => part === '.' || part === '..');
}

function send(reply, status, body) {
  reply.writeHead(status, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' });
  reply.end(JSON.stringify(body));
}

async function relay(incoming, reply) {
  if (incoming.method !== 'POST' || incoming.url !== '/__candid_preview') {
    send(reply, 404, { error: '预览入口不存在。' });
    return;
  }
  if (incoming.headers.origin !== origin && incoming.headers.origin !== undefined) {
    send(reply, 403, { error: '只允许本地预览页面访问。' });
    return;
  }
  try {
    const chunks = [];
    let size = 0;
    for await (const chunk of incoming) {
      size += chunk.length;
      if (size > 1024 * 1024) throw new Error('请求过大。');
      chunks.push(chunk);
    }
    const payload = JSON.parse(Buffer.concat(chunks));
    if (!validCall(payload)) throw new Error('无效的本地请求。');
    send(reply, 200, await callCore(payload.method, payload.path, payload.body));
  } catch (error) {
    send(reply, 400, { error: error.message });
  }
}

process.once('SIGINT', () => void shutdown(0));
process.once('SIGTERM', () => void shutdown(0));
try {
  core = spawn(binary, ['serve', '--root', library, '--run-dir', runDirectory,
    '--socket', socket, '--parent-pid', String(process.pid)], { stdio: ['ignore', 'ignore', 'inherit'] });
  core.on('error', (error) => { console.error(error.message); void shutdown(1); });
  core.on('exit', (code) => { if (!stopping) void shutdown(code ?? 1); });
  await seed();
  bridge = createServer((incoming, reply) => { void relay(incoming, reply); });
  const bridgePort = await new Promise((done, fail) => {
    bridge.once('error', fail);
    bridge.listen(0, '127.0.0.1', () => done(bridge.address().port));
  });
  vite = spawn(process.execPath, [join(uiDir, 'node_modules/vite/bin/vite.js'), '--port', String(port)], {
    cwd: uiDir, stdio: 'inherit', env: { ...process.env, CANDID_WINDOWS_PREVIEW_PORT: String(bridgePort) },
  });
  vite.on('error', (error) => { console.error(error.message); void shutdown(1); });
  vite.on('exit', (code) => { if (!stopping) void shutdown(code ?? 1); });
  console.log(`Candid synthetic core preview: ${origin}/?core=1`);
} catch (error) {
  console.error(error.message);
  await shutdown(1);
}
