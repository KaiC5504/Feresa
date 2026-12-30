// Written by tools/phone-icons.mjs from the PC's icons. Change those, or that script, and run it again.

/// The PC's icons, each on its 24 point grid.
nonisolated enum IconName: CaseIterable {
    /// agents in apps/desktop/src/chat/icons.tsx
    case agents
    /// clip in apps/desktop/src/chat/icons.tsx
    case attach
    /// back in apps/desktop/src/ui/Icon.tsx
    case back
    /// own drawing in tools/phone-icons.mjs
    case batch
    /// bell in apps/desktop/src/ui/Icon.tsx
    case bell
    /// branch in apps/desktop/src/chat/icons.tsx
    case branch
    /// bulb in apps/desktop/src/chat/icons.tsx
    case bulb
    /// chat in apps/desktop/src/ui/Icon.tsx
    case chat
    /// check in apps/desktop/src/chat/icons.tsx
    case check
    /// chevron in apps/desktop/src/chat/icons.tsx
    case chevron
    /// chev-d in apps/desktop/src/chat/icons.tsx
    case chevronDown
    /// own drawing in tools/phone-icons.mjs
    case choose
    /// circle in apps/desktop/src/chat/icons.tsx
    case circle
    /// close in apps/desktop/src/ui/Icon.tsx
    case close
    /// copy in apps/desktop/src/chat/icons.tsx
    case copy
    /// desktop in apps/desktop/src/ui/Icon.tsx
    case desktop
    /// devices in apps/desktop/src/ui/Icon.tsx
    case devices
    /// dot in apps/desktop/src/chat/icons.tsx
    case dot
    /// down in apps/desktop/src/chat/icons.tsx
    case down
    /// download in apps/desktop/src/ui/Icon.tsx
    case download
    /// own drawing in tools/phone-icons.mjs
    case draft
    /// edit in apps/desktop/src/chat/icons.tsx
    case edit
    /// enter in apps/desktop/src/chat/icons.tsx
    case enter
    /// eye in apps/desktop/src/chat/icons.tsx
    case eye
    /// file in apps/desktop/src/chat/icons.tsx
    case file
    /// find in apps/desktop/src/ui/Icon.tsx
    case find
    /// flow in apps/desktop/src/chat/icons.tsx
    case flow
    /// fold in apps/desktop/src/chat/icons.tsx
    case fold
    /// folder in apps/desktop/src/ui/Icon.tsx
    case folder
    /// forward in apps/desktop/src/ui/Icon.tsx
    case forward
    /// globe in apps/desktop/src/ui/Icon.tsx
    case globe
    /// home in apps/desktop/src/ui/Icon.tsx
    case home
    /// image in apps/desktop/src/chat/icons.tsx
    case image
    /// issue in apps/desktop/src/github/icons.tsx
    case issue
    /// key in apps/desktop/src/ui/Icon.tsx
    case key
    /// laptop in apps/desktop/src/ui/Icon.tsx
    case laptop
    /// merged in apps/desktop/src/github/icons.tsx
    case merged
    /// more in apps/desktop/src/ui/Icon.tsx
    case more
    /// phone in apps/desktop/src/ui/Icon.tsx
    case phone
    /// own drawing in tools/phone-icons.mjs
    case phoneOff
    /// pick in apps/desktop/src/ui/Icon.tsx
    case pick
    /// play in apps/desktop/src/ui/Icon.tsx
    case play
    /// plug in apps/desktop/src/chat/icons.tsx
    case plug
    /// plus in apps/desktop/src/ui/Icon.tsx
    case plus
    /// pr in apps/desktop/src/github/icons.tsx
    case pull
    /// own drawing in tools/phone-icons.mjs
    case pullFailed
    /// own drawing in tools/phone-icons.mjs
    case question
    /// reload in apps/desktop/src/ui/Icon.tsx
    case reload
    /// back in apps/desktop/src/chat/icons.tsx
    case rewind
    /// send in apps/desktop/src/chat/icons.tsx
    case send
    /// skill in apps/desktop/src/chat/icons.tsx
    case skill
    /// own drawing in tools/phone-icons.mjs
    case sliders
    /// stop in apps/desktop/src/chat/icons.tsx
    case stop
    /// terminal in apps/desktop/src/chat/icons.tsx
    case terminal
    /// tool in apps/desktop/src/chat/icons.tsx
    case tool
    /// up in apps/desktop/src/chat/icons.tsx
    case up
    /// upload in apps/desktop/src/ui/Icon.tsx
    case upload
    /// warn in apps/desktop/src/chat/icons.tsx
    case warn
    /// globe in apps/desktop/src/chat/icons.tsx
    case web

    /// Filled as well as stroked.
    var isFilled: Bool { self == .stop }

    var outline: String {
        switch self {
        case .agents: "M9 11 C10.933 11 12.5 9.433 12.5 7.5 C12.5 5.567 10.933 4 9 4 C7.067 4 5.5 5.567 5.5 7.5 C5.5 9.433 7.067 11 9 11 Z M3 20 C3 16.7 5.7 14 9 14 C12.3 14 15 16.7 15 20 M16 4.5 C17.329 5.031 18.201 6.319 18.201 7.75 C18.201 9.181 17.329 10.469 16 11 M18 14.3 C19.8 15.2 21 17.2 21 20"
        case .attach: "M20 11.5 L12.5 19 C10.509 20.493 7.724 20.295 5.964 18.536 C4.205 16.776 4.007 13.991 5.5 12 L13 4.5 C14.298 3.202 16.402 3.202 17.7 4.5 C18.998 5.798 18.998 7.902 17.7 9.2 L10.2 16.7 C9.527 17.298 8.505 17.268 7.869 16.631 C7.232 15.995 7.202 14.973 7.8 14.3 L14.8 7.3"
        case .back: "M15 6 L9 12 L15 18"
        case .batch: "M9 18 C12.314 18 15 15.314 15 12 C15 8.686 12.314 6 9 6 C5.686 6 3 8.686 3 12 C3 15.314 5.686 18 9 18 Z M14.5 6.6 C16.57 7.603 17.885 9.7 17.885 12 C17.885 14.3 16.57 16.397 14.5 17.4"
        case .bell: "M6 17 L6 11 C6 7.686 8.686 5 12 5 C15.314 5 18 7.686 18 11 L18 17 Z M4 17 L20 17 M10.5 20.5 L13.5 20.5"
        case .branch: "M8 5 L8 14 M8 19 C9.105 19 10 18.105 10 17 C10 15.895 9.105 15 8 15 C6.895 15 6 15.895 6 17 C6 18.105 6.895 19 8 19 Z M16 9 C17.105 9 18 8.105 18 7 C18 5.895 17.105 5 16 5 C14.895 5 14 5.895 14 7 C14 8.105 14.895 9 16 9 Z M16 9 C16 13.5 8 11.5 8 15"
        case .bulb: "M9 18 L15 18 M10 21 L14 21 M12 3 C9.379 2.984 7.051 4.67 6.25 7.166 C5.449 9.661 6.36 12.388 8.5 13.9 C9.1 14.4 9.5 15.1 9.5 16 L14.5 16 C14.5 15.1 14.9 14.4 15.5 13.9 C17.64 12.388 18.551 9.661 17.75 7.166 C16.949 4.67 14.621 2.984 12 3 Z"
        case .chat: "M5 5 L19 5 L19 15 L11 15 L7 19 L7 15 L5 15 Z"
        case .check: "M5 12.5 L9.5 17 L19 7.5"
        case .chevron: "M9 6 L15 12 L9 18"
        case .chevronDown: "M7 10 L12 15 L17 10"
        case .choose: "M8 9.5 L12 5.5 L16 9.5 M8 14.5 L12 18.5 L16 14.5"
        case .circle: "M12 20 C16.418 20 20 16.418 20 12 C20 7.582 16.418 4 12 4 C7.582 4 4 7.582 4 12 C4 16.418 7.582 20 12 20 Z"
        case .close: "M6 6 L18 18 M18 6 L6 18"
        case .copy: "M9 9 L20 9 L20 20 L9 20 Z M5 15 L5 4 L16 4"
        case .desktop: "M3 5 L21 5 L21 17 L3 17 Z M9 21 L15 21 M12 17 L12 21"
        case .devices: "M10 16 L3 16 L3 5 L19 5 L19 9 M6 20 L10 20 M14 13 L21 13 L21 20 L14 20 Z"
        case .dot: "M12 20 C16.418 20 20 16.418 20 12 C20 7.582 16.418 4 12 4 C7.582 4 4 7.582 4 12 C4 16.418 7.582 20 12 20 Z M12 13 C12.552 13 13 12.552 13 12 C13 11.448 12.552 11 12 11 C11.448 11 11 11.448 11 12 C11 12.552 11.448 13 12 13 Z"
        case .down: "M12 5 L12 19 M6 13 L12 19 L18 13"
        case .download: "M12 4 L12 15 M7 11 L12 16 L17 11 M5 20 L19 20"
        case .draft: "M20 12 C20 13.07 19.785 14.13 19.368 15.115 M17.657 17.657 C16.9 18.414 15.999 19.011 15.007 19.413 M12 20 C10.93 20 9.87 19.785 8.885 19.368 M6.343 17.657 C5.586 16.9 4.989 15.999 4.587 15.007 M4 12 C4 10.93 4.215 9.87 4.632 8.885 M6.343 6.343 C7.1 5.586 8.001 4.989 8.993 4.587 M12 4 C13.07 4 14.13 4.215 15.115 4.632 M17.657 6.343 C18.414 7.1 19.011 8.001 19.413 8.993"
        case .edit: "M4 20 L8 20 L19 9 L15 5 L4 16 Z"
        case .enter: "M19 6 L19 13 L6 13 M10 9 L6 13 L10 17"
        case .eye: "M2.5 12 C2.5 12 6 5.5 12 5.5 C18 5.5 21.5 12 21.5 12 C21.5 12 18 18.5 12 18.5 C6 18.5 2.5 12 2.5 12 Z M12 15 C13.657 15 15 13.657 15 12 C15 10.343 13.657 9 12 9 C10.343 9 9 10.343 9 12 C9 13.657 10.343 15 12 15 Z"
        case .file: "M14 3 L6 3 L6 21 L18 21 L18 7 Z M14 3 L14 7 L18 7"
        case .find: "M11 4 C7.134 4 4 7.134 4 11 C4 14.866 7.134 18 11 18 C14.866 18 18 14.866 18 11 C18 7.134 14.866 4 11 4 Z M20 20 L16 16"
        case .flow: "M4 4 L10 4 L10 10 L4 10 Z M14 14 L20 14 L20 20 L14 20 Z M7 10 L7 14 C7 15.657 8.343 17 10 17 L14 17"
        case .fold: "M4 7 L20 7 M7 12 L17 12 M10 17 L14 17"
        case .folder: "M3 7 C3 5.895 3.895 5 5 5 L9 5 L11 7.5 L19 7.5 C20.105 7.5 21 8.395 21 9.5 L21 17 C21 18.105 20.105 19 19 19 L5 19 C3.895 19 3 18.105 3 17 Z"
        case .forward: "M9 6 L15 12 L9 18"
        case .globe: "M12 4 C7.582 4 4 7.582 4 12 C4 16.418 7.582 20 12 20 C16.418 20 20 16.418 20 12 C20 7.582 16.418 4 12 4 Z M4 12 L20 12 M12 4 C17 9 17 15 12 20 M12 4 C7 9 7 15 12 20"
        case .home: "M4 11 L12 4 L20 11 M6 9.5 L6 20 L18 20 L18 9.5"
        case .image: "M4 5 L20 5 L20 19 L4 19 Z M4 16 L9 11 L13 15 L15 13 L20 18 M15.5 9.5 L15.51 9.5"
        case .issue: "M12 20 C16.418 20 20 16.418 20 12 C20 7.582 16.418 4 12 4 C7.582 4 4 7.582 4 12 C4 16.418 7.582 20 12 20 Z M12 13.5 C12.828 13.5 13.5 12.828 13.5 12 C13.5 11.172 12.828 10.5 12 10.5 C11.172 10.5 10.5 11.172 10.5 12 C10.5 12.828 11.172 13.5 12 13.5 Z"
        case .key: "M13 8.5 C13 6.015 10.985 4 8.5 4 C6.015 4 4 6.015 4 8.5 C4 10.985 6.015 13 8.5 13 C10.985 13 13 10.985 13 8.5 Z M11.7 11.7 L20 20 M16.5 16.5 L14 19"
        case .laptop: "M5 5 L19 5 L19 16 L5 16 Z M2 20 L22 20"
        case .merged: "M6 8.2 C7.215 8.2 8.2 7.215 8.2 6 C8.2 4.785 7.215 3.8 6 3.8 C4.785 3.8 3.8 4.785 3.8 6 C3.8 7.215 4.785 8.2 6 8.2 Z M6 20.2 C7.215 20.2 8.2 19.215 8.2 18 C8.2 16.785 7.215 15.8 6 15.8 C4.785 15.8 3.8 16.785 3.8 18 C3.8 19.215 4.785 20.2 6 20.2 Z M18 14.2 C19.215 14.2 20.2 13.215 20.2 12 C20.2 10.785 19.215 9.8 18 9.8 C16.785 9.8 15.8 10.785 15.8 12 C15.8 13.215 16.785 14.2 18 14.2 Z M6 8.2 L6 15.8 M8 7.5 C9.5 10.5 12.5 12 15.8 12"
        case .more: "M5.5 12 L6.5 12 M11.5 12 L12.5 12 M17.5 12 L18.5 12"
        case .phone: "M8 3 L16 3 C17.105 3 18 3.895 18 5 L18 19 C18 20.105 17.105 21 16 21 L8 21 C6.895 21 6 20.105 6 19 L6 5 C6 3.895 6.895 3 8 3 Z M11 18 L13 18"
        case .phoneOff: "M8 3 L16 3 C17.105 3 18 3.895 18 5 L18 19 C18 20.105 17.105 21 16 21 L8 21 C6.895 21 6 20.105 6 19 L6 5 C6 3.895 6.895 3 8 3 Z M2.5 5.5 L21.5 18.5"
        case .pick: "M5 5 L10 19 L12.5 12.5 L19 10 Z"
        case .play: "M8 5.5 L8 18.5 L18.5 12 Z"
        case .plug: "M9 3 L9 8 M15 3 L15 8 M6 8 L18 8 L18 11 C18 14.314 15.314 17 12 17 C8.686 17 6 14.314 6 11 Z M12 17 L12 21"
        case .plus: "M12 5 L12 19 M5 12 L19 12"
        case .pull: "M6 8.2 C7.215 8.2 8.2 7.215 8.2 6 C8.2 4.785 7.215 3.8 6 3.8 C4.785 3.8 3.8 4.785 3.8 6 C3.8 7.215 4.785 8.2 6 8.2 Z M6 20.2 C7.215 20.2 8.2 19.215 8.2 18 C8.2 16.785 7.215 15.8 6 15.8 C4.785 15.8 3.8 16.785 3.8 18 C3.8 19.215 4.785 20.2 6 20.2 Z M18 20.2 C19.215 20.2 20.2 19.215 20.2 18 C20.2 16.785 19.215 15.8 18 15.8 C16.785 15.8 15.8 16.785 15.8 18 C15.8 19.215 16.785 20.2 18 20.2 Z M6 8.2 L6 15.8 M18 15.8 L18 10 C18 8.343 16.657 7 15 7 L11 7 M13 4.5 L10.5 7 L13 9.5"
        case .pullFailed: "M6 8.4 C7.325 8.4 8.4 7.325 8.4 6 C8.4 4.675 7.325 3.6 6 3.6 C4.675 3.6 3.6 4.675 3.6 6 C3.6 7.325 4.675 8.4 6 8.4 Z M6 20.4 C7.325 20.4 8.4 19.325 8.4 18 C8.4 16.675 7.325 15.6 6 15.6 C4.675 15.6 3.6 16.675 3.6 18 C3.6 19.325 4.675 20.4 6 20.4 Z M6 8.4 L6 15.6 M18 10.4 L18 10 C18 8.343 16.657 7 15 7 L11 7 M13 4.5 L10.5 7 L13 9.5 M15 15 L21 21 M21 15 L15 21"
        case .question: "M12 20 C16.418 20 20 16.418 20 12 C20 7.582 16.418 4 12 4 C7.582 4 4 7.582 4 12 C4 16.418 7.582 20 12 20 Z M9.7 9.9 C9.718 8.796 10.518 7.861 11.606 7.672 C12.694 7.483 13.762 8.094 14.152 9.127 C14.541 10.16 14.142 11.324 13.2 11.9 C12.4 12.4 12 12.8 12 13.5 M12 16.3 L12 16.31"
        case .reload: "M20 12 C20.004 15.797 17.339 19.074 13.621 19.843 C9.903 20.613 6.156 18.663 4.653 15.176 C3.15 11.689 4.306 7.626 7.418 5.452 C10.53 3.277 14.743 3.59 17.5 6.2 M20 4 L20 8 L16 8"
        case .rewind: "M9 14 L4 9 L9 4 M4 9 L14 9 C17.314 9 20 11.686 20 15 C20 18.314 17.314 21 14 21 L11 21"
        case .send: "M4 12 L20 4 L14 20 L11 13 Z"
        case .skill: "M12 3 L14.2 8.4 L20 9 L15.6 12.8 L17 19 L12 15.8 L7 19 L8.4 12.8 L4 9 L9.8 8.4 Z"
        case .sliders: "M4 8 L12 8 M17 8 L20 8 M14.5 10.5 C15.881 10.5 17 9.381 17 8 C17 6.619 15.881 5.5 14.5 5.5 C13.119 5.5 12 6.619 12 8 C12 9.381 13.119 10.5 14.5 10.5 Z M4 16 L6.5 16 M11.5 16 L20 16 M9 18.5 C10.381 18.5 11.5 17.381 11.5 16 C11.5 14.619 10.381 13.5 9 13.5 C7.619 13.5 6.5 14.619 6.5 16 C6.5 17.381 7.619 18.5 9 18.5 Z"
        case .stop: "M7 7 L17 7 L17 17 L7 17 Z"
        case .terminal: "M5 7 L10 12 L5 17 M13 17 L19 17"
        case .tool: "M14.5 6.5 C12.981 5.806 11.191 6.13 10.01 7.31 C8.83 8.491 8.506 10.281 9.2 11.8 L4 17 L4 20 L7 20 L12.2 14.8 C13.719 15.494 15.509 15.17 16.69 13.99 C17.87 12.809 18.194 11.019 17.5 9.5 L14.9 12.1 L12.5 11.5 L11.9 9.1 Z"
        case .up: "M12 19 L12 5 M6 11 L12 5 L18 11"
        case .upload: "M12 16 L12 5 M7 9 L12 4 L17 9 M5 20 L19 20"
        case .warn: "M12 4 L21 19.5 L3 19.5 Z M12 10 L12 14 M12 17 L12 17.01"
        case .web: "M12 21 C16.971 21 21 16.971 21 12 C21 7.029 16.971 3 12 3 C7.029 3 3 7.029 3 12 C3 16.971 7.029 21 12 21 Z M3 12 L21 12 M12 3 C14.5 5.6 15.8 8.6 15.8 12 C15.8 15.4 14.5 18.4 12 21 C9.5 18.4 8.2 15.4 8.2 12 C8.2 8.6 9.5 5.6 12 3 Z"
        }
    }
}
