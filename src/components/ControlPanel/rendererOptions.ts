import { RenderDriverSupport, ScrcpyCapabilities } from '../../hooks/useScrcpy';

export interface RendererOption {
    value: string;
    label: string;
}

export function buildRendererOptions(
    renderDriverSupport: RenderDriverSupport,
    autoLabel: string = 'Auto'
): RendererOption[] {
    return [
        { value: 'auto', label: autoLabel },
        ...renderDriverSupport.supportedDrivers.map((driver) => ({
            value: driver.id,
            label: driver.label
        }))
    ];
}

export function mapRendererSelection(value: string): string | undefined {
    return value === 'auto' ? undefined : value;
}

export function buildHwdecOptions(
    capabilities: ScrcpyCapabilities,
    autoLabel: string = 'Auto'
): RendererOption[] {
    return [
        { value: 'auto', label: autoLabel },
        ...capabilities.supportedHwdec.map((opt) => ({
            value: opt.id,
            label: opt.label
        }))
    ];
}

export function mapHwdecSelection(value: string): string | undefined {
    return value === 'auto' ? undefined : value;
}
