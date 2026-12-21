import { useEffect, useRef, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import type { LucideIcon } from 'lucide-react';

interface Props {
  title: string;
  icon?: LucideIcon;
  size?: 'md' | 'wide';
  onClose(): void;
  footer?: ReactNode;
  children: ReactNode;
}

export function Modal({ title, icon: Icon, size = 'md', onClose, footer, children }: Props) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // Modal sobre modal (editor de script sobre a tarefa): só o de cima
      // fecha com Esc, senão o formulário de baixo se perdia junto.
      const all = document.querySelectorAll('.modal');
      if (e.key === 'Escape' && all[all.length - 1] === ref.current) onClose();
    };
    window.addEventListener('keydown', onKey);
    ref.current?.querySelector<HTMLElement>('input, textarea, select, button')?.focus();
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  // No body: um modal aberto de dentro de outro (editor de script dentro da
  // tarefa) não herda o posicionamento nem o Esc do de baixo.
  return createPortal(
    <div className="modal-overlay" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div ref={ref} className="modal" data-size={size === 'md' ? undefined : size} role="dialog" aria-modal="true" aria-label={title}>
        <h2 className="modal-header">{Icon && <Icon aria-hidden />}{title}</h2>
        <div className="modal-body">{children}</div>
        {footer && <footer className="modal-footer">{footer}</footer>}
      </div>
    </div>,
    document.body,
  );
}
