// Sent attachment cards against a disposable profile and scripted agent.
import { mkdirSync, mkdtempSync, rmSync, truncateSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import { buildApp, openBrowser, repo, startEngine } from './harness.mjs';
import { agentPath, writeComposerAgent } from './composer-fixture.mjs';

const scratch = mkdtempSync(join(repo, 'tmp', 'attachment-cards-'));
const home = join(scratch, 'home');
mkdirSync(home);
const fixtures = [
  ['Wiring-diagram-resources-and-long-file-name.pdf', '%PDF-1.4'],
  ['资源与解压说明-with-a-long-filename.txt', 'Test attachment'],
  ['archive.tar.gz', 'Archive fixture'],
  ['export.json', 'x'.repeat(251 * 1024)],
  ['archlinux.iso.sha256sum', 'Checksum fixture'],
  ['picture.png', Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64')],
];
const oversized = join(scratch, '11-big-33MB.bin');
writeFileSync(oversized, '');
truncateSync(oversized, 33 * 1024 * 1024);
const paths = fixtures.map(([name, bytes]) => { const path = join(scratch, name); writeFileSync(path, bytes); return path; });
const engine = await startEngine({ assets: process.env.ZUSE_ASSETS ?? buildApp(), env: { HOME: home } });
writeComposerAgent(agentPath(engine.root));
const minimumFont = Number(process.env.ZUSE_MIN_FONT_SIZE ?? 0);
const page = await openBrowser(engine.url, { width: 1280, height: 820, args: minimumFont ? [`--blink-settings=minimumFontSize=${minimumFont},minimumLogicalFontSize=${minimumFont}`] : [] });
const E = expression => page.eval(expression);
const iconFillsBox = selector => E(`(() => {
  const box = document.querySelector('${selector} .attachment-type-icon')?.parentElement;
  const icon = box?.querySelector('.attachment-type-icon')?.getBoundingClientRect();
  return !!icon && icon.width === box.clientWidth && icon.height === box.clientHeight;
})()`);
try {
  await page.waitFor(`window.__zuse?.state.connection.kind === 'connected' && window.__zuse.state.workspaceSynced`);
  if (minimumFont) assert.ok(await E(`(() => { const probe = document.createElement('span'); probe.style.cssText = 'position:absolute;font-size:1px;line-height:normal'; probe.textContent = 'Test'; document.body.append(probe); const height = probe.getBoundingClientRect().height; probe.remove(); return height >= ${minimumFont}; })()`), 'Chrome minimum font size is active');
  await page.press('.cmp-onboarding .cmp-link');
  await page.waitFor(`document.querySelector('.cmp-heading')?.textContent === 'What should we build today?'`);
  // Choose the scripted agent explicitly; discovery can otherwise select a host-installed agent.
  await page.press('.cmp-model');
  await page.waitFor(`document.querySelector('[aria-label="Search models"]') !== null`);
  await page.type('sonnet');
  await page.waitFor(`[...document.querySelectorAll('.cmp-model-row')].some(e => e.textContent.includes('Sonnet'))`);
  await E(`[...document.querySelectorAll('.cmp-model-row')].find(e => e.textContent.includes('Sonnet')).click(); true`);
  await page.waitFor(`document.querySelector('.cmp-model')?.textContent.includes('Sonnet')`);
  const doc = await page.call('DOM.getDocument', {});
  const input = await page.call('DOM.querySelector', { nodeId: doc.result.root.nodeId, selector: '.cmp-root input[type=file]' });
  for (const [name, content] of [
    ['colors.json', '{"hello": 42, "active": true}'],
    ['format.md', 'Try <kbd>Enter</kbd> and H<sub>2</sub>O.<br>Next <b onclick="bad()">unsafe</b> <img src="invalid">\n\n<details>\n<summary>Show **more**</summary>\n\n**Body**\n\n<details open><summary>Nested</summary>Inside</details>\n</details>'],
    ['source.html', '<script>window.__executed = true</script>'],
  ]) {
    const path = join(scratch, name);
    writeFileSync(path, content);
    await page.call('DOM.setFileInputFiles', { nodeId: input.result.nodeId, files: [path] });
    await page.waitFor(`!!document.querySelector('.cmp-thumb[data-state=ready]')`);
    await page.press(`button[aria-label="Open ${name}"]`);
    if (name.endsWith('.md')) {
      await page.waitFor(`document.querySelector('.attachment-markdown kbd')?.textContent === 'Enter'`);
      assert.ok(await E(`document.querySelector('.attachment-markdown sub')?.textContent === '2' && !document.querySelector('.attachment-markdown :is(img,script,[onclick])')`));
      await page.waitFor(`document.querySelector('.attachment-markdown summary strong')?.textContent === 'more'`);
      assert.ok(await E(`!document.querySelector('.attachment-markdown details').open`));
      await page.press('.attachment-markdown summary');
      await page.waitFor(`!!document.querySelector('.attachment-markdown details[open] details[open]')`);
      assert.ok(await E(`document.querySelector('.attachment-markdown details p strong')?.textContent === 'Body'`));
      await page.press('.attachment-markdown summary');
      assert.ok(await E(`!document.querySelector('.attachment-markdown details').open`));
    } else {
      await page.waitFor(`!!document.querySelector('.attachment-preview code span[style]')`);
      assert.equal(await E(`document.querySelector('.attachment-preview code').textContent`), content);
      assert.ok(await E(`!window.__executed && !document.querySelector('.attachment-preview :is(script,iframe)')`));
    }
    await page.press('[role=dialog] [aria-label="Close dialog"]');
    await page.waitFor(`!document.querySelector('[role=dialog]')`);
    await page.press('.cmp-thumb-remove');
  }
  await page.call('DOM.setFileInputFiles', { nodeId: input.result.nodeId, files: [oversized] });
  await page.waitFor(`document.querySelector('.cmp-thumb[data-state=error]') !== null`);
  assert.equal(await E(`document.querySelector('.cmp-thumb .attachment-meta').textContent`), '33 MB · BIN');
  assert.equal(await E(`document.querySelector('.cmp-thumb').offsetHeight`), 64, 'a rejected BIN file keeps the compact card height');
  assert.ok(await E(`document.querySelector('.cmp-thumb .cmp-attachment-icon').title.includes('32 MB')`), 'the warning icon explains the limit');
  assert.ok(await E(`document.querySelector('.cmp-thumb').getAttribute('aria-label').includes('32 MB')`), 'the error remains accessible');
  const limitAlert = `[...document.querySelectorAll('[role="alert"]')].some(e => e.offsetHeight && e.textContent.includes('32 MB'))`;
  assert.ok(await E(limitAlert), 'the limit is visible without hovering');
  if (process.env.ZUSE_SHOTS) await page.screenshot(join(process.env.ZUSE_SHOTS, 'oversized-attachment.png'));
  await E(`document.querySelector('.cmp-thumb-remove').click(); true`);
  assert.equal(await E(limitAlert), false);
  await page.waitFor(`document.querySelectorAll('.cmp-thumb').length === 0`);
  const batch = Array.from({ length: 24 }, (_, i) => {
    const path = join(scratch, `large-${i}.bin`);
    writeFileSync(path, '');
    truncateSync(path, 33 * 1024 * 1024);
    return path;
  });
  await page.call('DOM.setFileInputFiles', { nodeId: input.result.nodeId, files: batch });
  await page.waitFor(`document.querySelectorAll('.cmp-thumb').length === 24`);
  assert.ok(await E(`(() => {
    const tray = document.querySelector('.cmp-attachments');
    tray.scrollTop = tray.scrollHeight;
    return tray.clientHeight <= 240 && tray.scrollTop > 0 &&
      tray.lastElementChild.getBoundingClientRect().bottom <= tray.getBoundingClientRect().bottom;
  })()`), 'a large batch scrolls within three rows');
  await page.call('Emulation.setDeviceMetricsOverride', { width: 360, height: 420, deviceScaleFactor: 1, mobile: true });
  await page.waitFor(`getComputedStyle(document.querySelector('.cmp-attachments')).flexWrap === 'nowrap'`);
  assert.ok(await E(`(() => {
    const tray = document.querySelector('.cmp-attachments');
    tray.scrollLeft = tray.scrollWidth;
    return tray.clientHeight < 100 && tray.scrollLeft > 0 &&
      tray.lastElementChild.getBoundingClientRect().right <= tray.getBoundingClientRect().right;
  })()`), 'mobile tray scrolls in one compact row');
  await E(`document.activeElement.blur(); true`);
  await page.press('.cmp-thumb:last-child .cmp-thumb-remove');
  await page.waitFor(`document.querySelectorAll('.cmp-thumb').length === 23`);
  assert.ok(await E(`!document.activeElement.closest('.cmp-input')`), 'removing an attachment leaves the composer unfocused');
  // Android Back can dismiss the keyboard while leaving the textarea focused.
  await page.call('Emulation.setTouchEmulationEnabled', { enabled: true });
  await E(`document.querySelector('.cmp-input').focus(); true`);
  await page.waitFor(`document.activeElement.matches('.cmp-input')`);
  const point = await E(`(() => {
    const rect = document.querySelector('.cmp-thumb:last-child .cmp-thumb-remove').getBoundingClientRect();
    return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
  })()`);
  await page.call('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [point] });
  await page.call('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  await page.waitFor(`document.querySelectorAll('.cmp-thumb').length === 22`);
  assert.ok(await E(`!document.activeElement.matches('.cmp-input')`), 'touch removal releases a still-focused composer');
  await page.call('Emulation.setTouchEmulationEnabled', { enabled: false });
  await page.call('Emulation.clearDeviceMetricsOverride');
  await E(`document.querySelectorAll('.cmp-thumb-remove').forEach(button => button.click()); true`);
  await page.waitFor(`!document.querySelector('.cmp-thumb')`);
  // Hold actual upload RPCs so status/type layout is checked before completion.
  await E(`(() => {
    window.__attachmentSend = WebSocket.prototype.send;
    window.__heldAttachmentUploads = [];
    window.__commits = 0;
    WebSocket.prototype.send = function(data) {
      let frame; try { frame = JSON.parse(data); } catch {}
      if (frame?.method === 'UploadCommit') window.__commits++;
      if (frame?.method === 'UploadChunk') { window.__heldAttachmentUploads.push([this, data]); return; }
      return window.__attachmentSend.call(this, data);
    };
    return true;
  })()`);
  const cancelFile = join(scratch, 'cancel.bin');
  writeFileSync(cancelFile, Buffer.alloc(450000));
  await page.call('DOM.setFileInputFiles', { nodeId: input.result.nodeId, files: [cancelFile] });
  await page.waitFor(`window.__heldAttachmentUploads.length === 8`);
  await E(`(() => { const [socket, data] = window.__heldAttachmentUploads.pop(); window.__attachmentSend.call(socket, data); return true; })()`);
  await page.waitFor(`document.querySelector('.cmp-upload-ring')?.getAttribute('aria-valuenow') === '10' && window.__heldAttachmentUploads.length === 8`);
  await E(`document.querySelector('.cmp-thumb-remove').click(); for (const [socket, data] of window.__heldAttachmentUploads.splice(0)) window.__attachmentSend.call(socket, data); true`);
  await page.waitFor(`!document.querySelector('.cmp-thumb')`);
  await page.call('DOM.setFileInputFiles', { nodeId: input.result.nodeId, files: paths });
  await page.waitFor(`document.querySelectorAll('.cmp-thumb[data-state=uploading]').length === 6`);
  assert.ok(await E(`[...document.querySelectorAll('.cmp-thumb .attachment-details')].every(e => e.querySelector('.attachment-meta').title === e.querySelector('.attachment-name').title)`));
  assert.ok(await E(`[...document.querySelectorAll('.cmp-thumb .attachment-type')].every(e => e.textContent && e.scrollWidth <= e.clientWidth && e.getBoundingClientRect().right <= e.parentElement.getBoundingClientRect().right + 1)`));
  assert.ok(await E(`[...document.querySelectorAll('.cmp-thumb .attachment-type')].some(e => e.textContent === 'JSON') && [...document.querySelectorAll('.cmp-thumb .attachment-type')].some(e => e.textContent === 'SHA256SUM')`));
  await page.waitFor(`window.__heldAttachmentUploads.length >= 11`);
  assert.equal(await E(`window.__heldAttachmentUploads.length`), 11, 'only the six new files scheduled chunks');
  assert.equal(await E(`window.__commits`), 0);
  assert.equal(await E(`document.querySelectorAll('.cmp-upload-ring').length`), 6);
  if (process.env.ZUSE_SHOTS) await page.screenshot(join(process.env.ZUSE_SHOTS, 'attachment-types-uploading.png'));
  await E(`(() => { WebSocket.prototype.send = window.__attachmentSend; for (const [socket, data] of window.__heldAttachmentUploads) socket.send(data); return true; })()`);
  await page.waitFor(`document.querySelectorAll('.cmp-thumb[data-state=ready]').length === 6`);
  await page.waitFor(`new Set([...document.querySelectorAll('.cmp-attachment-icon img')].map(img => img.src)).size >= 4`);
  assert.ok(await iconFillsBox('.cmp-attachment-icon'), 'staged document icon fills the thumbnail');
  assert.ok(await E(`[...document.querySelectorAll('.cmp-thumb .attachment-status')].every(e => e.scrollWidth <= e.clientWidth && getComputedStyle(e).textOverflow !== 'ellipsis')`), 'staged file sizes are never truncated');
  assert.ok(await E(`[...document.querySelectorAll('.cmp-thumb .attachment-status')].some(e => e.textContent === '251 KB')`));
  await page.call('Emulation.setDeviceMetricsOverride', { width: 360, height: 420, deviceScaleFactor: 1, mobile: true });
  await page.waitFor(`getComputedStyle(document.querySelector('.cmp-attachments')).flexWrap === 'nowrap'`);
  if (process.env.ZUSE_SHOTS) await page.screenshot(join(process.env.ZUSE_SHOTS, 'mobile-attachment-tray.png'));
  await page.call('Emulation.clearDeviceMetricsOverride');
  await page.press('.cmp-input');
  await page.type('Check the attached files.');
  await page.key('Enter', 'Enter', 13);
  await page.waitFor(`document.querySelectorAll('.t-attachments .t-attachment-card').length === 6`, 30000);
  for (const width of [1280, 390]) {
    await page.call('Emulation.setDeviceMetricsOverride', { width, height: 820, deviceScaleFactor: 1, mobile: false });
    await page.waitFor(`[...document.querySelectorAll('.t-attachment-card .attachment-name')].some(e => e.textContent.includes('…'))`);
    const geometry = await E(`[...document.querySelectorAll('.t-attachment-card')].map(e => ({ width: e.offsetWidth, height: e.offsetHeight, text: e.textContent }))`);
    assert.ok(geometry.every(e => e.width === 192 && e.height >= 64), JSON.stringify({ viewport: width, geometry }));
    assert.ok(await E(`[...document.querySelectorAll('.t-attachment-card .attachment-name')].every(e => parseFloat(getComputedStyle(e).fontSize) >= 12 && !/\.(pdf|txt|gz|png)$/.test(e.textContent))`));
    assert.ok(await E(`[...document.querySelectorAll('.t-attachment-card .attachment-name')].every(e => { const range = document.createRange(); range.selectNodeContents(e); return range.getBoundingClientRect().width <= e.clientWidth + 1; })`), 'filename truncation fits the rendered font size');
    await page.waitFor(`[...document.querySelectorAll('.t-attachment-card .attachment-meta')].some(e => e.textContent === '15 B · TXT')`);
    assert.ok(await E(`[...document.querySelectorAll('.t-attachment-card .attachment-meta')].some(e => e.textContent.endsWith('TAR.GZ'))`));
    assert.ok(await E(`[...document.querySelectorAll('.t-attachment-card .attachment-details')].every(e => e.querySelector('.attachment-meta').title === e.querySelector('.attachment-name').title)`));
    assert.ok(await E(`[...document.querySelectorAll('.t-attachment-card .attachment-type')].every(e => e.scrollWidth <= e.clientWidth && e.getBoundingClientRect().right <= e.parentElement.getBoundingClientRect().right + 1)`));
    assert.ok(await E(`[...document.querySelectorAll('.t-attachment-card .attachment-status')].every(e => e.scrollWidth <= e.clientWidth && getComputedStyle(e).textOverflow !== 'ellipsis' && e.getBoundingClientRect().right <= e.closest('.t-attachment-card').getBoundingClientRect().right)`), 'sent file sizes are never truncated');
    assert.ok(await iconFillsBox('.attachment-card-icon'), 'sent document icon fills the thumbnail');
    assert.equal(await E(`document.querySelectorAll('.t-attachment-card [aria-label^="Download "]').length`), 6);
    if (process.env.ZUSE_SHOTS) await page.screenshot(join(process.env.ZUSE_SHOTS, `sent-attachment-cards-${width}.png`));
  }
  // Restore the viewport before exercising the file preview.
  await page.call('Emulation.setDeviceMetricsOverride', { width: 1280, height: 820, deviceScaleFactor: 1, mobile: false });
  await E(`document.querySelector('.t-attachment-card [aria-label="Open 资源与解压说明-with-a-long-filename.txt"]').click(); true`);
  await page.waitFor(`document.querySelector('.attachment-text')?.textContent === 'Test attachment'`);
  console.log('Sent attachment card layout, filename/type separation, sizes and text preview: passed');
} catch (error) {
  if (process.env.ZUSE_SHOTS) await page.screenshot(join(process.env.ZUSE_SHOTS, 'attachment-cards-failure.png'));
  throw error;
} finally {
  await page.close(); await engine.close(); rmSync(scratch, { recursive: true, force: true });
}
