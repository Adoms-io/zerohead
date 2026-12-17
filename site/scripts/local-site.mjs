import { execFileSync, spawn } from 'node:child_process'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const site = fileURLToPath(new URL('../', import.meta.url))
const wrangler = join(site, 'node_modules/.bin/wrangler')

export async function localSite(directory, { seed = false } = {}) {
  const assets = resolve(directory)
  const temp = await mkdtemp(join(tmpdir(), 'zh-next-wrangler-'))
  const configPath = join(temp, 'wrangler.json')
  const state = join(temp, 'state')
  const original = await readFile(join(site, 'wrangler.jsonc'), 'utf8')
  const config = JSON.parse(original.replace(/^\s*\/\/.*$/gm, ''))
  delete config.$schema
  delete config.routes
  config.main = join(site, config.main)
  config.assets.directory = assets
  for (const database of config.d1_databases) database.migrations_dir = join(site, database.migrations_dir)

  const env = { ...process.env, WRANGLER_SEND_METRICS: 'false', WRANGLER_LOG: 'error' }
  await writeFile(configPath, JSON.stringify(config))
  function cli(...args) {
    return execFileSync(wrangler, [...args, '--config', configPath, '--local', '--persist-to', state], {
      cwd: temp, env, encoding: 'utf8',
    })
  }
  let server
  let log = ''
  const running = () => server?.pid && server.exitCode === null && server.signalCode === null
  const stop = () => { if (running()) { try { process.kill(-server.pid) } catch {} } }
  process.on('exit', stop)
  async function close() {
    if (running()) {
      const stopped = new Promise(resolve => server.once('exit', resolve))
      stop()
      await stopped
    }
    process.off('exit', stop)
    await rm(temp, { recursive: true, force: true })
  }
  try {
    if (seed) {
      cli('d1', 'migrations', 'apply', 'zerohead-site-stats')
      await writeFile(join(temp, 'archive'), '0123456789')
      await writeFile(join(temp, 'latest'), 'version=0.0.0\nfile=zerohead-0.0.0-linux-x86_64.tar.gz\nsha256=00\n')
      cli('r2', 'object', 'put', 'zerohead-downloads/latest/linux-x86_64', '--file', join(temp, 'latest'))
      cli('r2', 'object', 'put', 'zerohead-downloads/releases/0.0.0/zerohead-0.0.0-linux-x86_64.tar.gz', '--file', join(temp, 'archive'))
    }
    // Let Wrangler bind a port before announcing it so concurrent checks cannot claim it.
    server = spawn(wrangler, [
      'dev', '--config', configPath, '--local', '--ip', '127.0.0.1', '--port', '0',
      '--inspector-port', '0', '--persist-to', state,
    ], { cwd: temp, env, detached: true, stdio: ['ignore', 'pipe', 'pipe', 'ipc'] })
    for (const stream of [server.stdout, server.stderr]) stream.on('data', chunk => { log += chunk })
    let timer
    const url = await new Promise((resolve, reject) => {
      const failed = () => reject(new Error(log || 'Wrangler did not start'))
      timer = setTimeout(failed, 30_000)
      server.once('error', reject)
      server.once('exit', failed)
      server.on('message', message => {
        const { event, port } = JSON.parse(message)
        if (event === 'DEV_SERVER_READY') resolve(`http://127.0.0.1:${port}`)
      })
    }).finally(() => clearTimeout(timer))
    return { url, close }
  } catch (error) {
    await close()
    throw error
  }
}
