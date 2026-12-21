import { describe, expect, it } from 'vitest';
// @ts-expect-error script .mjs sem tipos
import { manifest } from '../../scripts/updater-manifest.mjs';

describe('latest.json do updater', () => {
  it('aponta para a tag da versão e leva a assinatura', () => {
    const m = manifest({ version: '2.1.0', installer: 'C:/b/Kyrios Chronos_2.1.0_x64-setup.exe', signature: 'c2ln\n', pubDate: '2026-12-14T00:00:00Z' });
    expect(m.platforms['windows-x86_64']).toEqual({
      signature: 'c2ln',
      url: 'https://github.com/L1NDS0N/KyriosKronou/releases/download/v2.1.0/Kyrios%20Chronos_2.1.0_x64-setup.exe',
    });
  });

  it('recusa versão estranha e assinatura vazia', () => {
    expect(() => manifest({ version: 'latest', installer: 'a.exe', signature: 'x' })).toThrow();
    expect(() => manifest({ version: '2.1.0', installer: 'a.exe', signature: '  ' })).toThrow();
  });
});
