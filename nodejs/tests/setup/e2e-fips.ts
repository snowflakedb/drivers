import { executeCommand } from '../../scripts/common.mjs';

export default function setup() {
  executeCommand('npm', ['run', 'build:core', '--', '--fips']);
  executeCommand('npm', ['run', 'build:sdk']);
  executeCommand('npm', ['run', 'build:link-local']);
}
