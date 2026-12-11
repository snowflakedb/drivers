import { once } from 'node:events';
import http from 'node:http';
import https from 'node:https';
import tls from 'node:tls';
import { describe, expect, it, onTestFinished, vi } from 'vitest';
import type { ConnectionOptions } from '../types/sdk-types.js';
import { createConsoleCapture } from '../utils/fixtures.js';
import { stubEnv } from './utils/env.js';
import { createConnection, createLiveConnection } from './utils/fixtures.js';
import { connectAsyncWithErrorBD, findFreePort, isRunningNewDriverWithBD } from './utils/index.js';
import { createTlsCertificates } from './utils/tls-certificates.js';
import { loginSuccess } from './utils/wiremock/index.js';

async function startLocalServer(server: http.Server, port: number): Promise<void> {
  server.listen(port, '127.0.0.1');
  await once(server, 'listening');
  onTestFinished(async () => {
    server.closeAllConnections();
    await server[Symbol.asyncDispose]();
  });
}

async function createCrlTestEnvironment(options: {
  crlResponse: 'REVOKED' | { status: number };
}): Promise<ConnectionOptions> {
  const crlPort = await findFreePort();
  const certificates = createTlsCertificates({ crlUrl: `http://localhost:${crlPort}/ca.crl` });

  // Both drivers trust the test CA:
  // - The new driver reads NODE_EXTRA_CA_CERTS when a connection is created.
  // - The old driver uses Node's TLS, which reads NODE_EXTRA_CA_CERTS only when the process
  //   starts, so the CA is also added to Node's default CA list.
  const defaultRootCertificates = tls.getCACertificates('default');
  tls.setDefaultCACertificates([...defaultRootCertificates, certificates.caCertPem]);
  onTestFinished(() => tls.setDefaultCACertificates(defaultRootCertificates));
  stubEnv('NODE_EXTRA_CA_CERTS', certificates.caCertPath);

  const crlServer = http.createServer((req, res) => {
    req.resume();
    if (options.crlResponse === 'REVOKED') {
      res.writeHead(200, { 'Content-Type': 'application/pkix-crl' });
      res.end(certificates.revokedCrlDer);
    } else {
      res.writeHead(options.crlResponse.status);
      res.end();
    }
  });
  await startLocalServer(crlServer, crlPort);

  const snowflakeServer = https.createServer(
    { key: certificates.serverKeyPem, cert: certificates.serverCertPem },
    (req, res) => {
      req.resume();
      const body = req.url?.startsWith('/session/v1/login-request')
        ? loginSuccess().response.jsonBody
        : { success: true, data: null };
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify(body));
    },
  );
  const snowflakePort = await findFreePort();
  await startLocalServer(snowflakeServer, snowflakePort);

  return {
    host: 'localhost',
    port: snowflakePort,
    protocol: 'https',
    crlInMemoryCache: false,
    crlOnDiskCache: false,
  };
}

describe('certRevocationCheckMode', () => {
  it.each([
    { name: 'by default', certRevocationCheckMode: undefined },
    { name: 'in DISABLED mode', certRevocationCheckMode: 'DISABLED' as const },
  ])(
    'should connect $name when the server certificate is revoked',
    async ({ certRevocationCheckMode }) => {
      const connectionOptions = await createCrlTestEnvironment({ crlResponse: 'REVOKED' });
      const connection = await createLiveConnection({
        ...connectionOptions,
        certRevocationCheckMode,
      });
      expect(connection.isUp()).toBe(true);
    },
  );

  it('should reject the connection when the server certificate is revoked', async () => {
    const connectionOptions = await createCrlTestEnvironment({ crlResponse: 'REVOKED' });
    const connection = createConnection({
      ...connectionOptions,
      certRevocationCheckMode: 'ENABLED',
    });
    await expect(connectAsyncWithErrorBD(connection)).rejects.toMatchObject({
      name: 'NetworkError',
      code: 401001,
      message: isRunningNewDriverWithBD('BD#79')
        ? 'Network error. Could not reach Snowflake.'
        : expect.stringContaining('Certificate O:Snowflake Test,CN:localhost,SN:1001 is revoked'),
      cause: {
        message: expect.stringContaining(
          isRunningNewDriverWithBD('BD#79')
            ? 'CRL validation failed: end-entity certificate revoked'
            : 'Certificate O:Snowflake Test,CN:localhost,SN:1001 is revoked',
        ),
      },
    });
  });

  it('should log a warning and connect in ADVISORY mode when the CRL download fails', async () => {
    const stdout = createConsoleCapture();
    const connectionOptions = await createCrlTestEnvironment({ crlResponse: { status: 404 } });
    const connection = await createLiveConnection({
      ...connectionOptions,
      certRevocationCheckMode: 'ADVISORY',
    });
    expect(connection.isUp()).toBe(true);
    await vi.waitFor(() => {
      const logs = stdout.join('');
      if (isRunningNewDriverWithBD('BD#191')) {
        expect(logs).toContain('Failed to download CRL from localhost/ca.crl');
        expect(logs).toContain('CRL validation errors but no revoked chain; allowing (advisory)');
      } else {
        expect(logs).toContain(
          'Failed to check CRL revocation, but checkMode=ADVISORY. Allowing connection.',
        );
      }
    });
  });
});
