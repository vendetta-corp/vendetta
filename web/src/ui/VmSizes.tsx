// A VM's CPUs, memory, and disk, set with steppers from its kind's `[vms]` defaults.
import { LIMITS, type Sizes } from "../kit/hosts";
import { Stepper } from "./common";

/** CPUs, memory, and disk, as iOS's steppers; ids `PREFIX-cpus`, `PREFIX-memory`, `PREFIX-disk`. */
export function SizeSteppers({ sizes, onChange, prefix }: { sizes: Sizes; onChange: (sizes: Sizes) => void; prefix: string }) {
  return (
    <div className="steppers">
      <Stepper id={`${prefix}-cpus`} label="CPUs" value={sizes.cpus} {...LIMITS.cpus} onChange={(cpus) => onChange({ ...sizes, cpus })} />
      <Stepper id={`${prefix}-memory`} label="Memory" value={sizes.memory} {...LIMITS.memory} unit="GB" onChange={(memory) => onChange({ ...sizes, memory })} />
      <Stepper id={`${prefix}-disk`} label="Disk" value={sizes.disk} {...LIMITS.disk} unit="GB" onChange={(disk) => onChange({ ...sizes, disk })} />
    </div>
  );
}
