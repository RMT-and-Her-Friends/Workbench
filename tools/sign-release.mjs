// Offline release signing. The private key is read locally and never included
// in the envelope. The signature covers both the format marker and payload.
import {createPrivateKey, createPublicKey, sign} from 'node:crypto'
import {lstatSync, readFileSync, writeFileSync} from 'node:fs'

const MiB = 1024 * 1024
const usage = `Usage:
  node tools/sign-release.mjs public <key.pem>
  node tools/sign-release.mjs plugin <input.zip> <key.pem> <output.rmtplugin>`

function privateKey(file) {
  // A single '-' accepts the PKCS#8 key via a private pipe for local packaging.
  const key = createPrivateKey(readFileSync(file==='-'?0:file))
  if (key.asymmetricKeyType !== 'ed25519') throw new Error('Expected an Ed25519 private key')
  return key
}

function input(file, limit) {
  const info = lstatSync(file)
  if (!info.isFile() || info.nlink !== 1 || !info.size || info.size > limit) {
    throw new Error('Expected a nonempty, size-limited regular file: ' + file)
  }
  return readFileSync(file)
}

function release(file, key, output) {
  const marker = Buffer.from('RMTPLUGIN1\n')
  const payload = input(file, 128 * MiB - marker.length - 64)
  if (!output.endsWith('.rmtplugin')) throw new Error('Expected .rmtplugin output')
  if (payload.length < 4 || payload.readUInt32LE(0) !== 0x04034b50) throw new Error('Expected a plugin ZIP')
  const message = Buffer.concat([marker, payload])
  const signature = sign(null, message, privateKey(key))
  writeFileSync(output, Buffer.concat([message, signature]), {flag:'wx'})
}

function main([kind,...args]) {
  if (kind === 'public' && args.length === 1) {
    const {x} = createPublicKey(privateKey(args[0])).export({format:'jwk'})
    console.log(Buffer.from(x, 'base64url').toString('base64'))
  } else if (kind === 'plugin' && args.length === 3) {
    release(...args)
  } else throw new Error(usage)
}
try {
  main(process.argv.slice(2))
} catch (error) {
  console.error(error.message)
  process.exitCode = 1
}
