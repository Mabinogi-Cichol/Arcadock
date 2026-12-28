import assert from 'node:assert/strict'

export async function run({ page, capture, baseUrl }) {
  const go = path => page.goto(new URL(path, baseUrl).href, { waitUntil: 'networkidle' })
  const button = (name, scope = page) => scope.getByRole('button', { name, exact: true })
  const requestBody = async (method, path, action) => {
    const [response] = await Promise.all([
      page.waitForResponse(response => response.request().method() === method
        && new URL(response.url()).pathname === '/api/v1' + path),
      action(),
    ])
    assert.ok(response.ok(), `${method} ${path} returned ${response.status()}`)
    return response.request().postDataJSON()
  }

  await go('/console?tab=libraries')
  await button('新建游戏库').click()
  let editor = page.getByRole('dialog', { name: '新建游戏库' })
  let content = editor.getByLabel('库内容与平台')
  assert.equal(await content.inputValue(), 'pc')
  assert.equal(await editor.getByLabel('ROM 平台').count(), 0)
  await editor.getByLabel('目录路径', { exact: true }).fill('/games/ROM')

  const preview = () => requestBody('POST', '/admin/libraries/scan-preview',
    () => button('预览扫描结果', editor).click())
  const pcPreview = await preview()
  assert.equal(pcPreview.content_type, 'pc')
  assert.equal(pcPreview.platform, null)

  await content.selectOption('mixed')
  const mixedPreview = await preview()
  assert.equal(mixedPreview.content_type, 'rom')
  assert.equal(mixedPreview.platform, null)
  const samples = editor.getByRole('list', { name: '扫描样本' })
  await samples.getByText('多碟 ROM', { exact: true }).waitFor()
  await samples.getByText('GBA', { exact: true }).waitFor()
  await samples.scrollIntoViewIfNeeded()
  await capture('rom-mixed-scan-preview')

  await content.selectOption('single')
  const select = editor.getByLabel('ROM 平台')
  await select.selectOption('switch')
  assert.equal(await select.locator('optgroup[label="Nintendo"] option[value="switch"]').count(), 1)
  const name = editor.getByLabel('名称', { exact: true })
  assert.equal(await name.getAttribute('placeholder'), '例如：Nintendo Switch')
  const lockedPreview = await preview()
  assert.equal(lockedPreview.platform, 'switch')
  await samples.getByText('ROM 文件', { exact: true }).waitFor()
  await samples.getByText('Switch', { exact: true }).waitFor()
  assert.equal(await samples.getByRole('listitem').count(), 1)
  await samples.scrollIntoViewIfNeeded()
  await capture('rom-single-scan-preview')
  await name.fill('Switch 专属库')
  const created = await requestBody('POST', '/admin/libraries', () => button('保存', editor).click())
  assert.equal(created.content_type, 'rom')
  assert.equal(created.platform, 'switch')
  assert.deepEqual(created.scraper.providers, ['steam'])
  await editor.waitFor({ state: 'hidden' })

  await button('Switch 专属库 更多操作').click()
  await page.getByRole('menuitem', { name: '管理设置与目录' }).click()
  editor = page.getByRole('dialog', { name: '编辑游戏库' })
  content = editor.getByLabel('库内容与平台')
  assert.equal(await content.inputValue(), 'single')
  await content.selectOption('mixed')
  const updated = await requestBody('PUT', '/admin/libraries/lib-3', () => button('保存', editor).click())
  assert.equal(updated.content_type, 'rom')
  assert.equal(updated.platform, null)
  await editor.waitFor({ state: 'hidden' })
  await page.waitForLoadState('networkidle')

  await go('/libraries/lib-1')
  await page.getByText('潮汐观测站', { exact: true }).first().waitFor()
  const platformFilters = page.getByRole('group', { name: '平台', exact: true })
  assert.equal(await platformFilters.count(), 0)

  await go('/libraries/lib-rom')
  await button('竖版海报视图').click()
  await platformFilters.getByRole('button', { name: 'Switch 1' }).waitFor()
  await page.locator('.card-info').getByText(/· Switch · NSP$/).waitFor()
  await capture('rom-library-posters')
  await button('紧凑列表视图').click()
  const rows = page.locator('.game-card.variant-list')
  await rows.getByText('NSP', { exact: true }).first().waitFor()
  await rows.getByText('Switch', { exact: true }).first().waitFor()
  await capture('rom-library-list')

  await button('GBA 1', platformFilters).click()
  await page.waitForURL(url => url.searchParams.get('platform') === 'gba')
  await rows.locator('.card-title').getByText('像素奇旅', { exact: true }).waitFor()
  assert.equal(await rows.count(), 1)
  await button('清空筛选').click()
  await page.waitForURL(url => !url.searchParams.has('platform'))
  const switchMenu = button('云岛远航 快捷操作')
  await switchMenu.scrollIntoViewIfNeeded()
  await page.waitForTimeout(120)
  await switchMenu.click()
  const direct = page.getByRole('menuitem', { name: '直接下载' })
  await direct.waitFor()
  assert.equal(await direct.getAttribute('href'), '/api/v1/games/rom-switch/download')
  await page.keyboard.press('Escape')
  const ps1Menu = button('星轨纪事 快捷操作')
  await ps1Menu.scrollIntoViewIfNeeded()
  await page.waitForTimeout(120)
  await ps1Menu.click()
  await page.getByRole('menuitem', { name: '查看文件并下载' }).waitFor()

  const assertNoSteam = async () => {
    assert.equal(await page.getByRole('button', { name: /一键安装至 Steam/ }).count(), 0)
    assert.equal(await page.locator('.steam-fields').count(), 0)
    await button('下载封面与艺术图').waitFor()
  }
  await go('/games/rom-switch')
  await page.getByText('Nintendo Switch', { exact: true }).waitFor()
  await page.locator('.info-card').getByText('云岛远航.nsp', { exact: true }).waitFor()
  await page.getByRole('link', { name: '下载 ROM (NSP)' })
    .and(page.locator('a[download][href="/api/v1/games/rom-switch/download"]')).waitFor()
  await assertNoSteam()
  await capture('rom-single-detail')

  const executableRequests = []
  const watchExecutables = request => {
    if (new URL(request.url()).pathname.endsWith('/executables')) executableRequests.push(request.url())
  }
  page.on('request', watchExecutables)
  await button('预配置与素材管理').click()
  const drawer = page.getByRole('dialog', { name: '预配置与素材管理' })
  const override = drawer.getByLabel('所属平台')
  await override.waitFor()
  assert.equal(await override.locator('option:checked').textContent(), '自动识别（当前：Nintendo Switch）')
  assert.equal(await drawer.getByRole('heading', { name: '启动项与 Steam 预配置' }).count(), 0)
  assert.equal(await drawer.getByLabel(/launch\.exe|Proton|自动发现可执行文件/).count(), 0)
  await capture('rom-manage-drawer')
  await override.selectOption('gba')
  const savePlatform = () => requestBody('PUT', '/admin/games/rom-switch/meta',
    () => button('保存配置', drawer).click())
  assert.equal((await savePlatform()).platform, 'gba')
  await drawer.getByRole('combobox', { name: '所属平台' }).locator('option:checked').filter({ hasText: 'Game Boy Advance' }).waitFor({ state: 'attached' })
  await override.selectOption({ index: 0 })
  assert.equal((await savePlatform()).platform, null)
  await drawer.locator('option:checked').filter({ hasText: '自动识别（当前：Nintendo Switch）' }).waitFor({ state: 'attached' })
  page.off('request', watchExecutables)
  assert.deepEqual(executableRequests, [])

  await go('/games/rom-ps1')
  await page.locator('.info-card').getByText('碟片数', { exact: true }).waitFor()
  await assertNoSteam()
  const downloadAll = button('下载全部碟片（共 6 项）')
  await downloadAll.waitFor()
  await button('选择碟片 ▾').click()
  await button('复制全部直链').waitFor()
  const components = page.getByRole('list', { name: '组件明细' })
  for (const label of ['多碟清单', '光盘索引', '碟片', '数据/音轨']) {
    await components.getByText(label, { exact: true }).first().waitFor()
  }
  const links = await components.locator('a[download]').evaluateAll(anchors =>
    anchors.map(anchor => anchor.getAttribute('href')))
  assert.equal(links.length, 6)
  assert.ok(links.every(href => href.startsWith('/api/v1/games/rom-ps1/download?component=')))
  await capture('rom-multidisc-detail')
  await page.evaluate(() => {
    window.romDownloads = []
    document.addEventListener('click', event => {
      if (event.target.matches('a[download]')) {
        event.preventDefault()
        window.romDownloads.push(event.target.getAttribute('href'))
      }
    })
  })
  await downloadAll.click()
  assert.ok(await downloadAll.isDisabled())
  await downloadAll.and(page.locator(':enabled')).waitFor()
  assert.deepEqual(await page.evaluate(() => window.romDownloads), links)
}
