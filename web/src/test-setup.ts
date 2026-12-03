import '@testing-library/jest-dom/vitest';
import { cleanup } from '@solidjs/testing-library';
import { afterEach } from 'vitest';

// Vitest globals are off, so testing-library does not unmount between tests on its own.
afterEach(() => cleanup());
