import { useId, type InputHTMLAttributes, type ReactNode, type TextareaHTMLAttributes } from 'react';

interface FieldProps {
  label: string;
  hint?: ReactNode;
  error?: string | null;
  children: (id: string, describedBy: string | undefined) => ReactNode;
}

/** Rótulo + controle + dica/erro, com os ids de acessibilidade ligados. */
export function Field({ label, hint, error, children }: FieldProps) {
  const id = useId();
  const hintId = `${id}-hint`;
  const describedBy = hint || error ? hintId : undefined;
  return (
    <div className="field">
      <label className="field-label" htmlFor={id}>{label}</label>
      {children(id, describedBy)}
      {error ? <div id={hintId} className="field-error" role="alert">{error}</div> : hint ? <div id={hintId} className="field-hint">{hint}</div> : null}
    </div>
  );
}

export function Input({ invalid, ...props }: InputHTMLAttributes<HTMLInputElement> & { invalid?: boolean }) {
  return <input className="input" aria-invalid={invalid || undefined} {...props} />;
}

export function Textarea(props: TextareaHTMLAttributes<HTMLTextAreaElement>) {
  return <textarea className="input" {...props} />;
}

export interface SelectOption<V extends string> {
  value: V;
  label: string;
}

/** `<select>` com o visual do `.input`. Genérico no valor para o TS
 *  recusar uma opção que não existe no tipo do campo. */
export function Select<V extends string>({ id, value, options, onChange, ...rest }: {
  id?: string;
  value: V;
  options: SelectOption<V>[];
  onChange(v: V): void;
  'aria-describedby'?: string;
}) {
  return (
    <select id={id} className="input select" value={value} onChange={(e) => onChange(e.target.value as V)} {...rest}>
      {options.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
    </select>
  );
}

/** Lista de caixas de seleção (bancos carregados do servidor, por exemplo). */
export function CheckList({ items, selected, onChange, label }: { items: string[]; selected: string[]; onChange(v: string[]): void; label: string }) {
  const toggle = (item: string, on: boolean) => onChange(on ? [...selected, item] : selected.filter((s) => s !== item));
  return (
    <div className="checklist" role="group" aria-label={label}>
      {items.map((item) => (
        <label key={item} className="checklist-item">
          <input type="checkbox" checked={selected.includes(item)} onChange={(e) => toggle(item, e.target.checked)} />
          <span>{item}</span>
        </label>
      ))}
    </div>
  );
}
