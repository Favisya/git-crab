// Read only the CE external-wiki URL from a synthetic Forge checkpoint.
// Match src/ci/secrets.rs Scope::Integration and authenticate before parsing.
const crypto = require('node:crypto');
const fs = require('node:fs');
const assert = require('node:assert/strict');

const row = JSON.parse(fs.readFileSync(0, 'utf8'));
const key = fs.readFileSync(process.env.FBASE + '/repos/.forge-ci-variable-key');
assert.equal(crypto.createHash('sha256').update(key).digest('hex'), row.fingerprint);
const encrypted = Buffer.from(row.encrypted, 'hex');
const decipher = crypto.createDecipheriv('aes-256-gcm', key, encrypted.subarray(0, 12));
const identifiers = Buffer.alloc(16);
identifiers.writeBigInt64BE(BigInt(row.id), 8);
decipher.setAAD(Buffer.concat([
    Buffer.from('forge.integration.properties.v1\0'),
    Buffer.from(row.uuid.replaceAll('-', ''), 'hex'),
    identifiers,
    Buffer.from('external-wiki'),
]));
decipher.setAuthTag(encrypted.subarray(-16));
const properties = JSON.parse(Buffer.concat([decipher.update(encrypted.subarray(12, -16)), decipher.final()]));
assert.equal(properties.external_wiki_url, 'http://127.0.0.1:39623/help');
process.stdout.write(JSON.stringify({external_wiki_url: properties.external_wiki_url}));
