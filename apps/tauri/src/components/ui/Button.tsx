import type { ButtonHTMLAttributes, ReactNode } from 'react';
import type { LucideIcon } from 'lucide-react';

export type ButtonVariant = 'default' | 'primary' | 'outline' | 'danger';

interface Props extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: 'md' | 'sm';
  icon?: LucideIcon;
  children?: ReactNode;
}

/** Substitui btn-glow, btn-primary, btn-ghost, btn-outline, btn-secondary-sm,
 *  btn-danger… do Electron: uma classe, variante e tamanho por atributo. */
export function Button({ variant = 'default', size = 'md', icon: Icon, children, type = 'button', ...rest }: Props) {
  const iconOnly = !children;
  return (
    <button
      type={type}
      className="btn"
      data-variant={variant === 'default' ? undefined : variant}
      data-size={size === 'md' ? undefined : size}
      data-icon-only={iconOnly || undefined}
      {...rest}
    >
      {Icon && <Icon aria-hidden />}
      {children}
    </button>
  );
}
