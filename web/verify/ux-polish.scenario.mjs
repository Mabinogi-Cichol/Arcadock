export async function run({ page, capture, baseUrl, preset, theme }) {
  if (preset !== 'overflow') throw new Error('交互剧本需要 overflow 预设，以验证密集标签')
  const go = path => page.goto(new URL(path, baseUrl).href, { waitUntil: 'networkidle' })

  await go('/console?tab=settings')
  const navLinks = page.locator('.sidebar .library-nav a')
  const secondNavText = (await navLinks.nth(1).textContent())?.trim() ?? ''
  if (!secondNavText.includes('系统设置')) {
    throw new Error(`侧栏第 2 项应为「系统设置」，实际为：${secondNavText}`)
  }
  const primary = page.getByLabel('默认首选元数据语言')
  const secondary = page.getByLabel('默认第二语言（回退）')
  await primary.locator('option[value="de"]').waitFor({ state: 'attached' })
  await primary.locator('option[value="pt-BR"]').waitFor({ state: 'attached' })
  await page.getByRole('region', { name: '通用网络设置' }).waitFor()
  await primary.selectOption('en')
  if (await secondary.inputValue() !== '') throw new Error('第二语言与首选相同时应重置')
  await primary.selectOption('ja')
  await secondary.selectOption('ko')
  await page.getByRole('button', { name: '保存设置' }).click()
  await page.getByText('系统设置已保存').waitFor()
  await capture('system-settings-saved')
  await go('/console?tab=settings')
  await primary.waitFor()
  if (await primary.inputValue() !== 'ja' || await secondary.inputValue() !== 'ko') {
    throw new Error('重新加载后应显示已保存的系统设置')
  }

  const avatar = page.getByRole('button', { name: /账户菜单/ })
  const themeTrigger = page.getByRole('button', { name: /^外观主题：/ })
  const alternateTheme = theme === 'dark' ? 'light' : 'dark'
  const alternateOption = page.getByRole('menuitemradio', { name: theme === 'dark' ? '浅色' : '深色' })
  const systemOption = page.getByRole('menuitemradio', { name: '跟随系统' })
  const persistedTheme = value => page.waitForResponse(response =>
    new URL(response.url()).pathname === '/api/v1/auth/preferences'
      && response.ok() && response.request().postDataJSON().theme === value)
  await themeTrigger.click()
  await systemOption.and(page.locator('[aria-checked="true"]')).waitFor()
  await Promise.all([persistedTheme(alternateTheme), alternateOption.click()])
  await page.locator('html[data-theme="' + alternateTheme + '"]').waitFor()
  await go('/console?tab=settings')
  await themeTrigger.click()
  await alternateOption.and(page.locator('[aria-checked="true"]')).waitFor()
  await Promise.all([persistedTheme('system'), systemOption.click()])
  await themeTrigger.click()
  await systemOption.and(page.locator('[aria-checked="true"]')).waitFor()
  await capture('theme-menu-saved')
  await avatar.click()
  const avatarMenu = page.locator('.avatar-dropdown')
  await avatarMenu.waitFor()
  if (await avatarMenu.getByText('外观主题').count() !== 0) {
    throw new Error('头像菜单不应再包含外观主题设置')
  }

  await go('/console?tab=libraries')
  await page.getByRole('button', { name: '独立游戏 更多操作' }).click()
  await page.getByRole('menuitem', { name: '管理设置与目录' }).click()
  const editor = page.getByRole('dialog', { name: '编辑游戏库' })
  await editor.locator('.editor-section').filter({ hasText: '元数据刮削' }).getByRole('button', { name: '自定义' }).click()
  const language = editor.getByLabel('首选元数据语言')
  const fallback = editor.getByLabel('第二语言（回退）')
  await language.locator('option').first().filter({ hasText: '默认（跟随系统设置：日语）' }).waitFor({ state: 'attached' })
  await fallback.locator('option').first().filter({ hasText: '默认（跟随系统设置：韩语）' }).waitFor({ state: 'attached' })
  await language.selectOption('ja')
  await fallback.selectOption('en')
  await language.focus()
  await page.keyboard.press('Alt+ArrowDown')
  await capture('library-language-select')
  await page.keyboard.press('Alt+ArrowUp')
  await editor.getByRole('button', { name: '关闭弹窗' }).click()

  await go('/libraries/indie')
  await page.getByRole('button', { name: /展开全部/ }).click()
  await capture('tags-expanded')
  await page.getByRole('button', { name: /收起/ }).click()
  await page.getByRole('button', { name: /展开全部/ }).waitFor()
  await page.getByRole('button', { name: '扫描此库' }).first().click()
  const scan = page.getByRole('dialog', { name: '扫描游戏库' })
  await scan.getByRole('button', { name: '开始扫描' }).click()
  await scan.waitFor({ state: 'hidden' })
  await page.locator('.task-float-trigger').click()
  await page.locator('#active-task-panel').waitFor()
  await capture('task-float-expanded')

  await go('/console?tab=libraries')
  const badge = page.locator('.library-job-badge').first()
  await badge.waitFor()
  await capture('console-progress-ring')
  await badge.click()
  const jobDialog = page.getByRole('dialog', { name: '任务进度与记录' })
  await jobDialog.waitFor()
  await capture('console-job-dialog')
  await jobDialog.getByRole('button', { name: '关闭' }).click()

  const historyJob = {
    id: 'job-history',
    library_id: 'lib-1',
    status: 'completed',
    created_at: '2026-12-24T00:25:34Z',
    total: 2,
    processed: 2,
  }
  await page.route('**/api/v1/admin/scrape/jobs', async route => {
    await route.fulfill({ json: { jobs: [historyJob] } })
  })
  await page.route('**/api/v1/admin/scrape/jobs/job-history', async route => {
    await route.fulfill({
      json: {
        job: {
          ...historyJob,
          items: [
            { item_id: 'game-1', item_title: '潮汐观测站', status: 'unmatched', warnings: ['vndb search: low_confidence'] },
            { item_id: 'game-2', item_title: '雾中航线', status: 'succeeded', warnings: [] },
          ],
        },
      },
    })
  })
  await go('/console?tab=libraries')
  await page.locator('.library-job-badge').first().click()
  await jobDialog.waitFor()
  await jobDialog.getByRole('region', { name: '当前进行中' }).waitFor()
  const historySection = jobDialog.getByRole('region', { name: '上次刮削记录' })
  await historySection.waitFor()
  if (await historySection.locator('.task-progress, .task-bar').count() !== 0) {
    throw new Error('历史已完成任务不应再渲染进度条')
  }
  const toggleBtn = historySection.getByRole('button', { name: /展开明细/ })
  await toggleBtn.waitFor()
  await capture('console-job-dialog-history-collapsed')
  await toggleBtn.click()
  await historySection.getByRole('button', { name: '收起明细' }).waitFor()
  await capture('console-job-dialog-history-expanded')
}
