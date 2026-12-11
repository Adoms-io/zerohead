import { ChevronDown } from "lucide-react";

/** A select with the page's own chevron (an element, not an image, for the hosted app's policy). */
export function Pick(props: React.SelectHTMLAttributes<HTMLSelectElement>) {
  return (
    <span className="line-select">
      <select className="line-input" {...props} />
      <ChevronDown aria-hidden="true" />
    </span>
  );
}
