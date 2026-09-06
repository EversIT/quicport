import { defineConfig } from 'vitest/config';
import tsconfigPaths from 'vite-tsconfig-paths';

export default defineConfig({
  root: import.meta.dirname,
  plugins: [tsconfigPaths()],
  test: {
    name: 'tunnel-server',
    environment: 'node',
    globals: true,
    include: ['src/**/*.{test,spec}.{ts,mts,js}'],
    passWithNoTests: true,
    coverage: {
      provider: 'v8',
      reportsDirectory: '../../coverage/apps/tunnel-server',
      include: ['src/**/*.ts'],
    },
  },
});
