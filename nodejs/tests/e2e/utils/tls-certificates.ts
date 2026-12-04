import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { createTempDir } from './fixtures.js';

// TLS certificates for a mock HTTPS server:
// - a test CA certificate, which the client must trust,
// - a `localhost` server certificate signed by that CA, whose CRL URL is `crlUrl`,
// - a DER CRL signed by the CA that lists the server certificate as revoked.
export interface TlsCertificates {
  caCertPem: string;
  caCertPath: string;
  serverKeyPem: string;
  serverCertPem: string;
  revokedCrlDer: Buffer;
}

// The `openssl ca` database that `-gencrl` and `-revoke` read and write.
const CA_CONFIG = `
[ca]
default_ca = CA_default
[CA_default]
database = index.txt
serial = serial
crlnumber = crlnumber
default_md = sha256
default_crl_days = 30
`;

// The server certificate is valid for a year: both drivers skip CRL checks for short-lived
// certificates.
export function createTlsCertificates({ crlUrl }: { crlUrl: string }): TlsCertificates {
  const dir = createTempDir({ prefix: 'tls-certificates' });
  const openssl = (...args: string[]) => {
    execFileSync('openssl', args, { cwd: dir.path, stdio: 'pipe' });
  };

  dir.writeFile('ca.cnf', CA_CONFIG);
  dir.writeFile('index.txt', '');
  dir.writeFile('serial', '1000\n');
  dir.writeFile('crlnumber', '1000\n');
  dir.writeFile(
    'server.ext',
    [
      'basicConstraints=critical,CA:FALSE',
      'keyUsage=critical,digitalSignature,keyEncipherment',
      'extendedKeyUsage=serverAuth',
      'subjectAltName=DNS:localhost,IP:127.0.0.1',
      `crlDistributionPoints=URI:${crlUrl}`,
      'authorityKeyIdentifier=keyid',
      'subjectKeyIdentifier=hash',
    ].join('\n'),
  );

  openssl(
    'req',
    '-x509',
    '-newkey',
    'rsa:2048',
    '-nodes',
    '-keyout',
    'ca.key',
    '-out',
    'ca.pem',
    '-set_serial',
    '0x2001',
    '-days',
    '365',
    '-subj',
    '/CN=CRL Test CA/O=Snowflake Test',
    '-addext',
    'basicConstraints=critical,CA:TRUE',
    '-addext',
    'keyUsage=critical,keyCertSign,cRLSign',
  );
  openssl(
    'req',
    '-newkey',
    'rsa:2048',
    '-nodes',
    '-keyout',
    'server.key',
    '-out',
    'server.csr',
    '-subj',
    '/CN=localhost/O=Snowflake Test',
  );
  openssl(
    'x509',
    '-req',
    '-in',
    'server.csr',
    '-CA',
    'ca.pem',
    '-CAkey',
    'ca.key',
    '-set_serial',
    '0x1001',
    '-days',
    '365',
    '-extfile',
    'server.ext',
    '-out',
    'server.pem',
  );
  openssl(
    'ca',
    '-config',
    'ca.cnf',
    '-keyfile',
    'ca.key',
    '-cert',
    'ca.pem',
    '-revoke',
    'server.pem',
  );
  openssl(
    'ca',
    '-config',
    'ca.cnf',
    '-gencrl',
    '-keyfile',
    'ca.key',
    '-cert',
    'ca.pem',
    '-out',
    'revoked.crl.pem',
  );
  openssl('crl', '-in', 'revoked.crl.pem', '-outform', 'DER', '-out', 'revoked.crl');

  return {
    caCertPem: readFileSync(dir.resolve('ca.pem'), 'utf8'),
    caCertPath: dir.resolve('ca.pem'),
    serverKeyPem: readFileSync(dir.resolve('server.key'), 'utf8'),
    serverCertPem: readFileSync(dir.resolve('server.pem'), 'utf8'),
    revokedCrlDer: readFileSync(dir.resolve('revoked.crl')),
  };
}
