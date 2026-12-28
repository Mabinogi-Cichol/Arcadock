import assert from 'node:assert/strict'

export async function run({ page, capture, baseUrl, preset, theme, viewport }) {
  if (preset !== 'default') throw new Error('游戏详情验收需要 default 预设')
  const assets = Object.fromEntries(['cover_p', 'cover_wide', 'hero', 'logo', 'icon']
    .map(slot => [slot, `/api/v1/games/game-1/assets/${slot}`]))
  const base = {
    id: 'game-1', library_id: 'lib-1', folder_name: '详情验收', title: '详情验收', sort_title: '详情验收',
    source_kind: 'directory', version: '1.0', size_bytes: 2048, file_count: 2, has_metadata: true,
    category_path: ['冒险', '剧情'], assets,
    screenshots: [{ id: 'preview', url: assets.hero }], summary: '第一行简介。\n第二行简介。',
    download_url: '/api/v1/games/game-1/download',
    components: [{ name: 'base', kind: 'base', size_bytes: 2048, file_count: 2 }],
    launch: { exe: 'bin/game.exe', working_dir: 'bin', args: '' },
    steam: { tags: [], proton: { tool: 'Proton Experimental', env: {}, launch_options: '%command%' } },
    external_ids: {},
  }
  let detail = base
  await page.route('**/api/v1/games/game-1', route => route.fulfill({ json: detail }))
  const go = async () => {
    await page.goto(new URL('/games/game-1', baseUrl).href, { waitUntil: 'networkidle' })
    await page.getByRole('heading', { name: '游戏信息' }).waitFor()
  }
  const noOverflow = async () => assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false)

  await go()
  assert.equal(await page.locator('#steam-library-heading').count(), 0)
  assert.equal(await page.getByRole('heading', { name: '包含内容' }).count(), 0)
  assert.equal(await page.getByRole('button', { name: /选择组件|选择分卷|选择碟片/ }).count(), 0)
  await page.getByRole('heading', { name: '预览图集' }).waitFor()
  await page.getByRole('heading', { name: '关于此游戏' }).waitFor()
  await noOverflow()
  await capture('single-pc')
  await page.getByRole('button', { name: /一键安装至 Steam/ }).click()
  let dialog = page.getByRole('dialog', { name: 'Steam 入库辅助' })
  await dialog.getByRole('button', { name: '复制启动程序路径' }).waitFor()
  await dialog.getByRole('link', { name: '竖版海报' }).waitFor()
  await dialog.getByRole('button', { name: '预配置与素材管理' }).waitFor()
  await capture('steam-modal')
  await dialog.getByRole('button', { name: '关闭弹窗' }).click()

  detail = { ...base, source_kind: 'archive', source_file_name: 'game.part1.rar', archive_format: 'rar', components: [
    { name: 'game.part1.rar', kind: 'volume', size_bytes: 1024, file_count: 1 },
    { name: 'game.part2.rar', kind: 'volume', size_bytes: 1024, file_count: 1 },
  ] }
  await go()
  await page.getByRole('button', { name: /选择分卷/ }).click()
  await page.getByRole('list', { name: '组件明细' }).getByText('game.part2.rar').waitFor()
  await page.getByRole('button', { name: '复制全部直链' }).waitFor()
  await noOverflow()
  await capture('archive-download-menu')
  await page.keyboard.press('Escape')
  assert.equal(await page.getByRole('list', { name: '组件明细' }).count(), 0)
  await page.evaluate(() => document.addEventListener('click', event => {
    if (event.target.matches('a[download]')) event.preventDefault()
  }))
  await page.getByRole('button', { name: '下载全部分卷（共 2 卷）' }).click()
  await page.getByRole('button', { name: '下载全部分卷（共 2 卷）' }).and(page.locator(':enabled')).waitFor()
  await page.getByRole('button', { name: /选择分卷/ }).click()
  assert.equal(await page.getByText('已触发', { exact: true }).count(), 2)
  await page.locator('#download-options').getByText(/若浏览器拦截/).waitFor()

  detail = { ...base, source_kind: 'rom', platform: 'psx', rom_format: 'bin', components: [
    { name: 'disc1.bin', kind: 'disc', size_bytes: 1024, file_count: 1 },
    { name: 'disc2.bin', kind: 'disc', size_bytes: 1024, file_count: 1 },
  ] }
  await go()
  assert.equal(await page.getByRole('button', { name: /一键安装至 Steam/ }).count(), 0)
  await page.getByRole('button', { name: '下载封面与艺术图' }).click()
  dialog = page.getByRole('dialog', { name: '封面与艺术图素材' })
  await dialog.getByRole('link', { name: '竖版海报' }).waitFor()
  assert.equal(await dialog.locator('.steam-fields').count(), 0)
  await noOverflow()
  await capture('rom-artwork-modal')
  await dialog.getByRole('button', { name: '关闭弹窗' }).click()

  detail = { ...base, summary: null }
  await go()
  assert.equal(await page.locator('.about').count(), 0)
  assert.equal(await page.locator('.detail-content.no-summary .info-card').count(), 1)
  await noOverflow()
  await capture('no-summary')
}
