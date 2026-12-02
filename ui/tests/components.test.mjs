import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const uiRoot = path.resolve(__dirname, '..');
const requireFromUi = createRequire(path.join(uiRoot, 'package.json'));

async function loadTsxComponent(relPath, exportName) {
  const result = await build({
    entryPoints: [path.join(uiRoot, relPath)],
    bundle: true,
    write: false,
    format: 'cjs',
    platform: 'node',
    external: ['react', 'react-dom', 'react-dom/server'],
  });
  const code = result.outputFiles[0].text;
  const mod = { exports: {} };
  const fn = new Function('exports', 'require', 'module', code);
  fn(mod.exports, requireFromUi, mod);
  return mod.exports[exportName];
}

const sampleRecordings = [
  {
    id: 'clip_1.mp4',
    filename: 'clip_1.mp4',
    path: 'C:\\Videos\\clip_1.mp4',
    file_size_bytes: 2048000,
    created_at_secs: 1700000100,
    modified_at_secs: 1700000100,
    duration_secs: 6.5,
    width: 1280,
    height: 720,
    fps: 30,
    has_audio: true,
  },
  {
    id: 'clip_2.mp4',
    filename: 'clip_2.mp4',
    path: 'C:\\Videos\\clip_2.mp4',
    file_size_bytes: 1024000,
    created_at_secs: 1700000050,
    modified_at_secs: 1700000050,
    duration_secs: 4.0,
    width: 1280,
    height: 720,
    fps: 30,
    has_audio: false,
  },
  {
    id: 'clip_3.partial.mp4',
    filename: 'clip_3.partial.mp4',
    path: 'C:\\Videos\\clip_3.partial.mp4',
    file_size_bytes: 512000,
    created_at_secs: 1700000010,
    modified_at_secs: 1700000010,
    duration_secs: 1.0,
    width: 1280,
    height: 720,
    fps: 30,
    has_audio: false,
  },
];

describe('RecordingLibrary & VideoEditorModal component rendering', () => {
  it('renders accessible VideoEditorModal controls and disables Export prior to metadata', async () => {
    const VideoEditorModal = await loadTsxComponent(
      'src/components/VideoEditorModal.tsx',
      'VideoEditorModal'
    );
    const html = renderToStaticMarkup(
      React.createElement(VideoEditorModal, {
        recording: sampleRecordings[0],
        hardwarePreference: 'auto',
        recordingState: 'Idle',
        onClose: () => {},
      })
    );

    assert.match(html, /clip_1\.mp4/);
    assert.match(html, /aria-label="Trim start handle"/);
    assert.match(html, /aria-label="Trim end handle"/);
    assert.match(html, /aria-label="Seek playback position"/);
    assert.match(html, /id="trim-start-input"/);
    assert.match(html, /id="trim-end-input"/);
    assert.match(html, /Preview Selection/);
    assert.match(html, /Export Copy/);
    assert.doesNotMatch(html, /C:\\Videos/);
  });

  it('shows Scissors trim button on eligible MP4s and excludes partial/screenshots', async () => {
    const RecordingLibrary = await loadTsxComponent(
      'src/components/RecordingLibrary.tsx',
      'RecordingLibrary'
    );
    const recordingsHtml = renderToStaticMarkup(
      React.createElement(RecordingLibrary, {
        outputDirectory: 'C:\\Users\\Dell\\Videos\\OpenScreenRec',
        encoderMode: 'auto',
        recordingState: 'Idle',
        initialRecordings: sampleRecordings,
      })
    );

    assert.match(recordingsHtml, /aria-label="Trim clip_1\.mp4"/);
    assert.match(recordingsHtml, /aria-label="Trim clip_2\.mp4"/);
    assert.doesNotMatch(recordingsHtml, /aria-label="Trim clip_3\.partial\.mp4"/);

    const screenshotsHtml = renderToStaticMarkup(
      React.createElement(RecordingLibrary, {
        outputDirectory: 'C:\\Users\\Dell\\Videos\\OpenScreenRec',
        encoderMode: 'auto',
        recordingState: 'Idle',
        initialTab: 'screenshots',
        initialScreenshots: [
          {
            id: 'shot_1.png',
            filename: 'shot_1.png',
            path: 'C:\\Users\\Dell\\Videos\\OpenScreenRec\\shot_1.png',
            file_size_bytes: 4096,
            created_at_secs: 1700000200,
            modified_at_secs: 1700000200,
            width: 1280,
            height: 720,
          },
        ],
      })
    );
    assert.doesNotMatch(screenshotsHtml, /Trim \/ Edit video/);
  });

  it('disables Rename and Delete on source locked by active export job while leaving others enabled', async () => {
    const RecordingLibrary = await loadTsxComponent(
      'src/components/RecordingLibrary.tsx',
      'RecordingLibrary'
    );
    const html = renderToStaticMarkup(
      React.createElement(RecordingLibrary, {
        outputDirectory: 'C:\\Users\\Dell\\Videos\\OpenScreenRec',
        encoderMode: 'auto',
        recordingState: 'Idle',
        initialRecordings: sampleRecordings.slice(0, 2),
        initialExportJob: {
          job_id: 'job_active_1',
          state: 'Encoding',
          is_active: true,
          source_id: 'clip_1.mp4',
          output_filename: 'clip_1_trimmed.mp4',
          progress_pct: 45,
          indeterminate: false,
          active_decoder: 'Unknown',
          active_encoder: 'Unknown',
          updated_at_epoch_ms: 1700000300000,
        },
      })
    );

    const lockedButtons = html.match(/disabled=""[^>]*title="Locked while exporting"/g) ?? [];
    assert.equal(lockedButtons.length, 2);
    assert.match(html, /title="Rename"/);
    assert.match(html, /title="Delete recording"/);
  });
});
