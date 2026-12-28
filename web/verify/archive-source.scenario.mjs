import assert from 'node:assert/strict'

export async function run({ page, capture, baseUrl }) {
  const go = path => page.goto(new URL(path, baseUrl).href, { waitUntil: 'networkidle' })

  await go('/libraries/lib-1')
  await page.getByRole('button', { name: '竖版海报视图' }).click()
  const posters = page.locator('.game-card.variant-poster')
  const directory = posters.filter({ has: page.locator('.card-title', { hasText: '潮汐观测站' }) })
  await directory.waitFor()
  assert.doesNotMatch(await directory.locator('.card-info .muted').innerText(), / · (7Z|RAR)$/)
  await posters.getByText(/ · 7Z$/).waitFor()
  await posters.getByText(/ · RAR$/).waitFor()
  await capture('archive-posters')

  await page.getByRole('button', { name: '紧凑列表视图' }).click()
  const badges = page.locator('.game-card.variant-list .archive-badge')
  await badges.and(page.getByText('7Z', { exact: true })).waitFor()
  await badges.and(page.getByText('RAR', { exact: true })).waitFor()
  await capture('archive-list')

  await go('/games/game-archive-1')
  await page.locator('.info-card').getByText('White Album 2.7z', { exact: true }).waitFor()
  await page.getByRole('link', { name: '下载归档 (7Z)' })
    .and(page.locator('a[download][href="/api/v1/games/game-archive-1/download"]')).waitFor()
  await capture('archive-detail')

  const executableRequests = []
  const watchExecutables = request => {
    if (new URL(request.url()).pathname === '/api/v1/admin/games/game-archive-1/executables') {
      executableRequests.push(request)
    }
  }
  page.on('request', watchExecutables)
  await page.getByRole('button', { name: '预配置与素材管理' }).click()
  const drawer = page.getByRole('dialog', { name: '预配置与素材管理' })
  await drawer.getByText(/归档源不支持自动扫描压缩包内文件/).waitFor()
  for (const field of ['launch.exe', 'working_dir', 'launch.args']) {
    await drawer.getByLabel(field, { exact: true }).waitFor()
  }
  assert.equal(await drawer.getByLabel('自动发现可执行文件', { exact: true }).count(), 0)
  assert.equal(await drawer.getByRole('button', { name: '刷新候选' }).count(), 0)
  await drawer.getByRole('heading', { name: '启动项与 Steam 预配置' })
    .evaluate(heading => heading.scrollIntoView({ block: 'start' }))
  await capture('archive-manage-drawer')
  page.off('request', watchExecutables)
  assert.equal(executableRequests.length, 0, '归档抽屉不应请求可执行文件候选')

  await go('/games/game-archive-2')
  await page.locator('.info-card').getByText('分卷数', { exact: true }).waitFor()
  const downloadAll = page.getByRole('button', { name: '下载全部分卷（共 2 卷）' })
  await downloadAll.waitFor()
  await page.getByRole('button', { name: /选择分卷/ }).click()
  const volumes = page.getByRole('list', { name: '组件明细' })
  const expectedLinks = ['SteinsGate.part1.rar', 'SteinsGate.part2.rar'].map(name =>
    '/api/v1/games/game-archive-2/download?component=' + encodeURIComponent(name))
  for (const [index, href] of expectedLinks.entries()) {
    const row = volumes.getByRole('listitem').nth(index)
    await row.getByText(`SteinsGate.part${index + 1}.rar`, { exact: true }).waitFor()
    await row.getByRole('link', { name: /^下载此卷/ })
      .and(page.locator(`a[download][href="${href}"]`)).waitFor()
  }
  assert.equal(await page.locator('a[href="/api/v1/games/game-archive-2/download"]').count(), 0)
  await capture('archive-volume-detail')
  await page.evaluate(() => {
    window.volumeDownloads = []
    document.addEventListener('click', event => {
      if (event.target.matches('a[download]')) {
        event.preventDefault()
        window.volumeDownloads.push(event.target.getAttribute('href'))
      }
    })
  })
  await downloadAll.click()
  await page.waitForFunction(() => window.volumeDownloads.length >= 2)
  await downloadAll.and(page.locator(':enabled')).waitFor()
  assert.deepEqual(await page.evaluate(() => window.volumeDownloads), expectedLinks)

  await go('/console?tab=libraries')
  await page.getByRole('button', { name: '独立游戏 更多操作' }).click()
  await page.getByRole('menuitem', { name: '管理设置与目录' }).click()
  const editor = page.getByRole('dialog', { name: '编辑游戏库' })
  const rules = editor.locator('.editor-section').filter({
    has: page.getByRole('heading', { name: /目录扫描规则/ }),
  })
  await rules.getByRole('button', { name: '自定义' }).click()
  const archiveSwitch = rules.getByRole('switch', { name: '扫描压缩包归档' })
  assert.ok(await archiveSwitch.isChecked(), '归档扫描应默认开启')
  const preview = rules.getByRole('button', { name: '预览扫描结果' })
  await preview.click()
  const samples = rules.getByRole('list', { name: '扫描样本' })
  for (const [key, label] of [
    ['archive_file', '归档包'],
    ['wrapped_archive', '包裹归档'],
    ['archive_volume', '分卷归档'],
    ['leaf_dir', '游戏目录'],
  ]) {
    await samples.getByTitle(key, { exact: true }).and(samples.getByText(label, { exact: true })).first().waitFor()
  }
  await archiveSwitch.evaluate(input => input.scrollIntoView({ block: 'center' }))
  await capture('archive-scan-preview')

  await archiveSwitch.uncheck()
  await rules.getByText(/不含压缩包/).waitFor()
  const [response] = await Promise.all([
    page.waitForResponse(response => new URL(response.url()).pathname === '/api/v1/admin/libraries/scan-preview'),
    preview.click(),
  ])
  assert.equal(response.request().postDataJSON().scan.include_archives, false)
  await samples.getByTitle('leaf_dir').first().waitFor()
  assert.equal(await samples.getByTitle('archive_file').count(), 0)
}
