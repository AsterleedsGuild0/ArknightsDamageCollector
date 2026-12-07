import {
  type DynamicScheme,
  Hct,
  SchemeTonalSpot,
  argbFromHex,
  hexFromArgb,
} from '@material/material-color-utilities';
import type { ThemeDefinition } from 'vuetify';

/** Material 3 roles from a tonal-spot scheme, named as Vuetify theme colors. */
function colors(scheme: DynamicScheme): Record<string, string> {
  const roles: Record<string, number> = {
    background: scheme.background,
    'on-background': scheme.onBackground,
    surface: scheme.surface,
    'on-surface': scheme.onSurface,
    'surface-bright': scheme.surfaceBright,
    'surface-light': scheme.surfaceContainerHigh,
    'surface-variant': scheme.surfaceVariant,
    'on-surface-variant': scheme.onSurfaceVariant,
    'surface-container-low': scheme.surfaceContainerLow,
    'surface-container': scheme.surfaceContainer,
    'surface-container-high': scheme.surfaceContainerHigh,
    primary: scheme.primary,
    'on-primary': scheme.onPrimary,
    'primary-container': scheme.primaryContainer,
    'on-primary-container': scheme.onPrimaryContainer,
    secondary: scheme.secondary,
    'on-secondary': scheme.onSecondary,
    'secondary-container': scheme.secondaryContainer,
    'on-secondary-container': scheme.onSecondaryContainer,
    tertiary: scheme.tertiary,
    'on-tertiary': scheme.onTertiary,
    error: scheme.error,
    'on-error': scheme.onError,
    'error-container': scheme.errorContainer,
    'on-error-container': scheme.onErrorContainer,
    outline: scheme.outline,
    'outline-variant': scheme.outlineVariant,
  };
  return Object.fromEntries(Object.entries(roles).map(([name, argb]) => [name, hexFromArgb(argb)]));
}

/** Light and dark Vuetify themes generated from one seed color. */
export function materialThemes(seed: string): Record<'light' | 'dark', ThemeDefinition> {
  const source = Hct.fromInt(argbFromHex(seed));
  const theme = (dark: boolean): ThemeDefinition => ({
    dark,
    colors: colors(new SchemeTonalSpot(source, dark, 0)),
  });
  return { light: theme(false), dark: theme(true) };
}
