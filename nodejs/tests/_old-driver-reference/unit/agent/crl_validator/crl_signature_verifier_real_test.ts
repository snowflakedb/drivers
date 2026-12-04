import assert from 'assert';
import fs from 'fs';
import path from 'path';
import rfc5280 from 'asn1.js-rfc5280';
import { isCrlSignatureValid } from '../../../../lib/agent/crl_validator/crl_signature_verifier';
import { ALGORITHM_OID } from '../../../../lib/agent/crl_validator/oids';
import { createCertificateKeyPair } from './test_utils';

const FIXTURES_DIR = path.join(__dirname, 'fixtures');

describe('isCrlSignatureValid with real OpenSSL-generated CRL', () => {
  // since-snapshot: changed in f5da5e40
  describe('RSASSA-PSS SHA-256', () => {
    let rawCrl: Buffer;
    let caPem: string;

    before(() => {
      rawCrl = fs.readFileSync(path.join(FIXTURES_DIR, 'pss_sha256.crl'));
      caPem = fs.readFileSync(path.join(FIXTURES_DIR, 'pss_sha256_ca.pem'), 'utf8');
    });

    // since-snapshot: changed in f5da5e40
    it('validates the CRL against its CA public key', () => {
      const crl = rfc5280.CertificateList.decode(rawCrl, 'der');
      const signatureOid = crl.signatureAlgorithm.algorithm.join('.');
      assert.strictEqual(signatureOid, ALGORITHM_OID.RSASSA_PSS);
      const isValid = isCrlSignatureValid(rawCrl, caPem);
      assert.strictEqual(isValid, true);
    });

    // since-snapshot: changed in f5da5e40
    it('rejects the CRL when verified against an unrelated key', () => {
      const unrelatedKeyPair = createCertificateKeyPair();
      const isValid = isCrlSignatureValid(rawCrl, unrelatedKeyPair.publicKeyPem);
      assert.strictEqual(isValid, false);
    });
  });
});
