import { spawn } from 'node:child_process'
import { mkdir, writeFile } from 'node:fs/promises'
import { createServer } from 'node:net'
import { isAbsolute, join, resolve } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'
import { parseArgs } from 'node:util'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { chromium } from 'playwright-core'
import { installMocks, presets } from './mocks.mjs'

const webDir = fileURLToPath(new URL('../', import.meta.url))
const host = '127.0.0.1'
const viewports = {
  desktop: { width: 1440, height: 900 },
  mobile: { width: 390, height: 844 },
}
const coreRoutes = ['/', '/all', '/console?tab=settings', '/libraries/indie', '/games/潮汐观测站~game-1', '/console?tab=libraries']

function choice(value, allowed, flag) {
  if (!allowed.includes(value)) throw new Error(flag + ' 必须为 ' + allowed.join('、'))
  return value
}

function list(value, flag) {
  const items = value.split(',').map(item => item.trim())
  if (items.includes('')) throw new Error(flag + ' 包含空值')
  return items
}

function httpUrl(value, flag) {
  const url = new URL(value)
  if (url.protocol !== 'http:' && url.protocol !== 'https:') {
    throw new Error(flag + ' 必须为 HTTP(S) URL')
  }
  return url.href
}

function optionsFromCli() {
  const { values } = parseArgs({
    options: {
      mode: { type: 'string', default: 'mock' },
      routes: { type: 'string' },
      preset: { type: 'string', default: 'default' },
      themes: { type: 'string', default: 'dark,light' },
      viewports: { type: 'string', default: 'desktop,mobile' },
      scenario: { type: 'string' },
      'base-url': { type: 'string' },
      'api-target': { type: 'string' },
      'out-dir': { type: 'string' },
      soft: { type: 'boolean', default: false },
    },
  })
  const mode = choice(values.mode, ['mock', 'live'], '--mode')
  const preset = choice(values.preset, presets, '--preset')
  if (mode === 'mock' && (values['base-url'] !== undefined || values['api-target'] !== undefined)) {
    throw new Error('--base-url 和 --api-target 适用于 live 模式')
  }
  if (values['base-url'] !== undefined && values['api-target'] !== undefined) {
    throw new Error('--api-target 需要由脚本启动临时 Vite，不能与 --base-url 同用')
  }
  let defaults = coreRoutes
  if (mode === 'mock' && preset === 'empty') defaults = ['/', '/all', '/console?tab=settings', '/console?tab=libraries']
  if (mode === 'mock' && preset === 'uninitialized') defaults = ['/setup']
  const routes = values.routes === undefined ? defaults : list(values.routes, '--routes')
  for (const route of routes) {
    if (!route.startsWith('/') || new URL(route, 'http://arcadock.test').origin !== 'http://arcadock.test') {
      throw new Error('--routes 需要站内路径，例如 /console?tab=libraries')
    }
  }
  return {
    mode, preset, routes, scenario: values.scenario, soft: values.soft, outDir: values['out-dir'],
    themes: list(values.themes, '--themes').map(theme => choice(theme, ['dark', 'light'], '--themes')),
    viewportNames: list(values.viewports, '--viewports')
      .map(viewport => choice(viewport, Object.keys(viewports), '--viewports')),
    baseUrl: values['base-url'] === undefined ? null : httpUrl(values['base-url'], '--base-url'),
    apiTarget: values['api-target'] === undefined ? null : httpUrl(values['api-target'], '--api-target'),
  }
}

async function freePort() {
  const server = createServer()
  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(0, host, resolve)
  })
  const { port } = server.address()
  await new Promise((resolve, reject) => {
    server.close(error => error ? reject(error) : resolve())
  })
  return port
}

function startVite(port, apiTarget) {
  const env = { ...process.env }
  if (apiTarget) env.VITE_API_TARGET = apiTarget
  const child = spawn(process.execPath, [
    join(webDir, 'node_modules', 'vite', 'bin', 'vite.js'),
    '--host', host, '--port', String(port), '--strictPort',
  ], { cwd: webDir, env, stdio: ['ignore', 'inherit', 'inherit'], windowsHide: true })
  let failure
  child.once('error', error => { failure = error })
  const closed = new Promise(resolve => child.once('close', (code, signal) => {
    failure ??= new Error('Vite 退出（' + (signal ?? code) + '）')
    resolve()
  }))
  return {
    async ready(baseUrl) {
      const deadline = Date.now() + 15_000
      while (Date.now() < deadline) {
        if (failure) throw failure
        const response = await fetch(baseUrl, { signal: AbortSignal.timeout(500) }).catch(() => null)
        if (response) await response.body?.cancel()
        if (failure) throw failure
        if (response?.ok) return
        await delay(100)
      }
      throw new Error('等待 Vite 就绪超时：' + baseUrl)
    },
    async stop() {
      child.kill()
      await closed
    },
  }
}

async function launchBrowser() {
  const executablePath = process.env.VERIFY_EXECUTABLE_PATH
  const channel = process.env.VERIFY_BROWSER_CHANNEL
  if (executablePath) {
    if (!isAbsolute(executablePath)) throw new Error('VERIFY_EXECUTABLE_PATH 必须为绝对路径')
    return {
      browser: await chromium.launch({ headless: true, executablePath }),
      browserChannel: 'executablePath',
    }
  }
  if (channel) {
    return { browser: await chromium.launch({ headless: true, channel }), browserChannel: channel }
  }
  try {
    return { browser: await chromium.launch({ headless: true, channel: 'msedge' }), browserChannel: 'msedge' }
  } catch (edgeError) {
    try {
      return { browser: await chromium.launch({ headless: true, channel: 'chrome' }), browserChannel: 'chrome' }
    } catch (chromeError) {
      throw new AggregateError([edgeError, chromeError], '无法启动本机 Edge 或 Chrome')
    }
  }
}

function slug(name) {
  return name.normalize('NFC').toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '-')
    .replace(/^-|-$/g, '').slice(0, 64) || 'home'
}

async function inspectPage({ page, options, report, outDir, theme, viewport, scenario }) {
  const pending = { consoleErrors: [], pageErrors: [], failedRequests: [] }
  const onPageError = error => pending.pageErrors.push(error.message)
  const onConsole = message => {
    if (message.type() === 'error') pending.consoleErrors.push(message.text())
  }
  const onFailed = request => pending.failedRequests.push({
    method: request.method(), url: request.url(), error: request.failure()?.errorText,
  })
  const onResponse = response => {
    if (response.status() >= 400) {
      pending.failedRequests.push({
        method: response.request().method(), url: response.url(), status: response.status(),
      })
    }
  }
  page.on('pageerror', onPageError)
  page.on('console', onConsole)
  page.on('requestfailed', onFailed)
  page.on('response', onResponse)

  const drain = entry => {
    for (const [key, errors] of Object.entries(pending)) {
      report.summary[key] += errors.length
      if (entry) entry[key].push(...errors)
      errors.length = 0
    }
  }

  const baseUrl = report.baseUrl
  let lastEntry
  const capture = async name => {
    await page.waitForLoadState('networkidle')
    await page.evaluate(() => document.fonts.ready.then(() => undefined))
    const number = String(report.entries.length + 1).padStart(2, '0')
    const screenshot = [number, slug(name), viewport, theme].join('-') + '.png'
    await page.screenshot({ path: join(outDir, screenshot), fullPage: true, animations: 'disabled' })
    const { scrollWidth, clientWidth } = await page.evaluate(() => {
      const root = document.documentElement
      return { scrollWidth: root.scrollWidth, clientWidth: root.clientWidth }
    })
    const hasHorizontalOverflow = scrollWidth > clientWidth
    lastEntry = {
      name, url: page.url(), viewport, theme, screenshot, scrollWidth, clientWidth,
      hasHorizontalOverflow, consoleErrors: [], pageErrors: [], failedRequests: [],
    }
    drain(lastEntry)
    report.entries.push(lastEntry)
    report.summary.totalShots++
    if (hasHorizontalOverflow) report.summary.horizontalOverflows++
  }

  try {
    await page.addInitScript(theme => localStorage.setItem('arcadock.theme', theme), theme)
    if (options.mode === 'mock') await installMocks(page, options.preset, baseUrl)
    if (scenario) {
      await scenario({ page, capture, baseUrl, preset: options.preset, theme, viewport })
    } else {
      for (const route of options.routes) {
        await page.goto(new URL(route, baseUrl).href)
        await capture(route)
      }
    }
  } finally {
    page.off('pageerror', onPageError)
    page.off('console', onConsole)
    page.off('requestfailed', onFailed)
    page.off('response', onResponse)
    drain(lastEntry)
  }
}

async function main() {
  const options = optionsFromCli()
  let scenario
  if (options.scenario !== undefined) {
    const module = await import(pathToFileURL(resolve(options.scenario)).href)
    if (typeof module.run !== 'function') throw new Error('--scenario 必须导出 run 函数')
    scenario = module.run
  }
  const start = new Date()
  const startedAt = start.toISOString()
  const runId = startedAt.replace(/[:.]/g, '-')
  const outDir = options.outDir === undefined
    ? join(webDir, '.verify-output', runId)
    : resolve(options.outDir)
  const report = {
    runId, mode: options.mode, preset: options.preset, browserChannel: null,
    baseUrl: options.baseUrl, startedAt, durationMs: 0,
    summary: { totalShots: 0, pageErrors: 0, consoleErrors: 0, failedRequests: 0, horizontalOverflows: 0 },
    entries: [],
  }
  await mkdir(outDir, { recursive: true })
  let vite
  let browser
  try {
    if (!report.baseUrl) {
      const port = await freePort()
      report.baseUrl = 'http://' + host + ':' + port + '/'
      vite = startVite(port, options.apiTarget)
      await vite.ready(report.baseUrl)
    }
    const launched = await launchBrowser()
    browser = launched.browser
    report.browserChannel = launched.browserChannel
    for (const viewport of options.viewportNames) {
      for (const theme of options.themes) {
        const context = await browser.newContext({ viewport: viewports[viewport], colorScheme: theme })
        try {
          const page = await context.newPage()
          await inspectPage({ page, options, report, outDir, theme, viewport, scenario })
        } finally {
          await context.close()
        }
      }
    }
  } finally {
    try {
      try {
        await browser?.close()
      } finally {
        await vite?.stop()
      }
    } finally {
      report.durationMs = Date.now() - start.getTime()
      const reportPath = join(outDir, 'report.json')
      await writeFile(reportPath, JSON.stringify(report, null, 2) + '\n')
      console.log(reportPath)
    }
  }
  const { pageErrors, consoleErrors, failedRequests, horizontalOverflows } = report.summary
  if (!options.soft && (pageErrors || consoleErrors || failedRequests || horizontalOverflows)) process.exitCode = 1
}

try {
  await main()
} catch (error) {
  console.error(error)
  process.exitCode = 1
}
