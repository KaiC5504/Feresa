import FeresaLink
import SwiftUI
import UIKit

extension Moment {
    init(of: PageMoment, min: String?, max: String?, step: Double?, from: String?) {
        let kind: Kind = switch of {
        case .date: .date
        case .time: .time
        case .dateTime: .dateTime
        case .month: .month
        case .week: .week
        }
        self.init(kind, min: min, max: max, step: step, from: from)
    }
}

/// A date or a time, by iOS's own calendar and wheels.
struct MomentAsk: View {
    let title: String
    let field: Moment
    let canClear: Bool
    /// As HTML writes it; empty clears the field.
    let give: (String) -> Void
    @State private var at: Int
    @State private var height: CGFloat = 0

    init(title: String, field: Moment, value: String, required: Bool, give: @escaping (String) -> Void) {
        (self.title, self.field, self.give) = (title, field, give)
        canClear = !required && !value.isEmpty
        _at = State(initialValue: field.start(value))
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(title.isEmpty ? fallback : title).type(20, .semibold).tracking(-0.3)
                        .lineLimit(2)
                        .accessibilityAddTraits(.isHeader)
                    if field.kind == .week { Text(week).type(16).foregroundStyle(Color.text2) }
                }
                .padding(.horizontal, 20)
                picker.padding(.horizontal, 12)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, 28)
            .padding(.bottom, 8)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = max(height, $0) }
        }
        .scrollBounceBehavior(.basedOnSize)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            HStack(spacing: 10) {
                if canClear { Button("Clear") { give("") }.buttonStyle(WideButton()) }
                Button("Done") { give(field.write(at)) }.buttonStyle(WideButton(white: true))
            }
            .padding(.init(top: 8, leading: 20, bottom: 12, trailing: 20))
            .background(Color.sheet)
        }
        .foregroundStyle(Color.text1)
        .presentationDetents(height == 0 ? [.medium] : [.height(height + 72), .large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Color.sheet)
    }

    private var fallback: String {
        switch field.kind {
        case .date: "Choose a date"
        case .time: "Choose a time"
        case .dateTime: "Choose a date and time"
        case .month: "Choose a month"
        case .week: "Choose a week"
        }
    }

    @ViewBuilder private var picker: some View {
        switch field.kind {
        case .date: DayCalendar(at: $at, allows: field.allows, limits: field.limits)
        case .week: WeekCalendar(at: $at, allows: field.allows, limits: field.limits)
        case .month: Wheels(field: field, at: $at).frame(maxWidth: .infinity)
        case .time:
            HStack(spacing: 0) {
                Wheels(field: field, at: $at)
                if !seconds.isEmpty {
                    Picker("Seconds", selection: second) {
                        ForEach(seconds, id: \.self) { Text(String(format: "%02d", $0)).font(.system(size: 21)).tag($0) }
                    }
                    .pickerStyle(.wheel)
                    .frame(width: 84)
                }
            }
            .frame(maxWidth: .infinity)
        case .dateTime:
            DayCalendar(at: day, allows: { day in allowsDay(day) }, limits: field.limits.map { Moment.floor($0.lowerBound, Moment.day)...Moment.floor($0.upperBound, Moment.day) })
            HStack(spacing: 10) {
                Text("Time").type(17, .medium)
                Spacer(minLength: 0)
                Wheels(field: field, at: $at, compact: true)
                if !seconds.isEmpty {
                    Picker("Seconds", selection: second) {
                        ForEach(seconds, id: \.self) { Text(String(format: "%02d s", $0)).tag($0) }
                    }
                    .tint(Color.text1)
                }
            }
            .padding(.horizontal, 8)
            .padding(.top, 4)
        }
    }

    private var seconds: [Int] { field.seconds(at: at) }

    private var second: Binding<Int> {
        Binding {
            let now = at - Moment.floor(at, Moment.minute) * Moment.minute
            return seconds.last { $0 * Moment.second <= now } ?? 0
        } set: {
            at = field.fit(Moment.floor(at, Moment.minute) * Moment.minute + $0 * Moment.second)
        }
    }

    private var day: Binding<Int> {
        Binding { Moment.floor(at, Moment.day) } set: { at = field.fit($0 * Moment.day + at - Moment.floor(at, Moment.day) * Moment.day) }
    }

    /// Some time of that day fits.
    private func allowsDay(_ day: Int) -> Bool {
        let start = day * Moment.day
        return [start, start + Moment.day - 1].contains { Moment.floor(field.fit($0), Moment.day) == day }
    }

    private var week: String {
        let (year, number) = Moment.yearAndWeek(at)
        let monday = Date(timeIntervalSince1970: Double(at * 7 - 3) * 86_400)
        var style = Date.IntervalFormatStyle(calendar: .page, timeZone: .gmt)
        style = style.month(.abbreviated).day()
        return "Week \(number) of \(String(year)), \((monday..<monday.addingTimeInterval(6 * 86_400)).formatted(style))"
    }
}

private extension Calendar {
    /// What a page's dates are told in, whichever calendar the phone is set to.
    static let page: Calendar = {
        var page = Calendar(identifier: .gregorian)
        (page.timeZone, page.locale) = (.gmt, .current)
        return page
    }()

    /// In the phone's own time zone, by which iOS marks today.
    static let days: Calendar = {
        var days = Calendar(identifier: .gregorian)
        days.locale = .current
        return days
    }()

    static let weeks: Calendar = {
        var weeks = days
        (weeks.firstWeekday, weeks.minimumDaysInFirstWeek) = (2, 4)
        return weeks
    }()

    func parts(ofDay at: Int) -> DateComponents {
        let (year, month, day) = Moment.civil(at)
        return DateComponents(calendar: self, year: year, month: month, day: day)
    }

    /// The calendar on the screen has an end; a field without one gets a hundred years around what it holds and around
    /// today, as pages put the year 1 or 9999 for "none".
    func span(_ days: ClosedRange<Int>, around at: Int) -> DateInterval {
        let today = Calendar.days.dateComponents([.year, .month, .day], from: .now).pageDay ?? at
        let (low, high) = (max(days.lowerBound, min(at, today) - 36_525), min(days.upperBound, max(at, today) + 36_525))
        let (from, to) = (date(from: parts(ofDay: low)) ?? .distantPast, date(from: parts(ofDay: high)) ?? .distantFuture)
        return DateInterval(start: from, end: max(from, to))
    }
}

/// Days and weeks are iOS's own calendar, which greys out what the page does not take.
private final class CalendarView: UICalendarView {
    init(_ calendar: Calendar, span: DateInterval, shows: DateComponents) {
        super.init(frame: .zero)
        (self.calendar, locale, timeZone) = (calendar, .current, calendar.timeZone)
        availableDateRange = span
        visibleDateComponents = shows
        wantsDateDecorations = false
        fontDesign = .default
        // Also behind today's number once it is chosen, which stays white.
        tintColor = UIColor(Color.text3)
        setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    }

    required init?(coder: NSCoder) { nil }

    func size(_ proposal: ProposedViewSize) -> CGSize {
        let width = proposal.width ?? 360
        let fits = systemLayoutSizeFitting(
            CGSize(width: width, height: 0), withHorizontalFittingPriority: .required, verticalFittingPriority: .fittingSizeLevel)
        return CGSize(width: width, height: fits.height)
    }
}

private struct DayCalendar: UIViewRepresentable {
    @Binding var at: Int
    let allows: (Int) -> Bool
    let limits: ClosedRange<Int>?

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> CalendarView {
        let days = Calendar.days
        let view = CalendarView(days, span: days.span(limits ?? .min / 2...(.max / 2), around: at), shows: days.parts(ofDay: at))
        let picks = UICalendarSelectionSingleDate(delegate: context.coordinator)
        view.selectionBehavior = picks
        picks.setSelected(days.parts(ofDay: at), animated: false)
        return view
    }

    func updateUIView(_ view: CalendarView, context: Context) {
        context.coordinator.of = self
        guard let picks = view.selectionBehavior as? UICalendarSelectionSingleDate, picks.selectedDate?.pageDay != at else { return }
        picks.setSelected(Calendar.days.parts(ofDay: at), animated: true)
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: CalendarView, context: Context) -> CGSize? { uiView.size(proposal) }

    final class Coordinator: NSObject, UICalendarSelectionSingleDateDelegate {
        var of: DayCalendar
        init(_ of: DayCalendar) { self.of = of }

        func dateSelection(_ selection: UICalendarSelectionSingleDate, canSelectDate date: DateComponents?) -> Bool {
            // A second tap would let go of the day.
            date?.pageDay.map(of.allows) ?? false
        }

        func dateSelection(_ selection: UICalendarSelectionSingleDate, didSelectDate date: DateComponents?) {
            if let day = date?.pageDay { of.at = day }
        }
    }
}

private struct WeekCalendar: UIViewRepresentable {
    @Binding var at: Int
    let allows: (Int) -> Bool
    let limits: ClosedRange<Int>?

    private static func parts(_ at: Int) -> DateComponents {
        let (year, week) = Moment.yearAndWeek(at)
        return DateComponents(calendar: .weeks, weekOfYear: week, yearForWeekOfYear: year)
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> CalendarView {
        let weeks = Calendar.weeks
        let days = limits.map { $0.lowerBound * 7 - 3...$0.upperBound * 7 + 3 }
        let view = CalendarView(weeks, span: weeks.span(days ?? .min / 2...(.max / 2), around: at * 7), shows: weeks.parts(ofDay: at * 7))
        let picks = UICalendarSelectionWeekOfYear(delegate: context.coordinator)
        view.selectionBehavior = picks
        picks.setSelected(Self.parts(at), animated: false)
        return view
    }

    func updateUIView(_ view: CalendarView, context: Context) { context.coordinator.of = self }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: CalendarView, context: Context) -> CGSize? { uiView.size(proposal) }

    final class Coordinator: NSObject, UICalendarSelectionWeekOfYearDelegate {
        var of: WeekCalendar
        init(_ of: WeekCalendar) { self.of = of }

        func week(ofYearSelection selection: UICalendarSelectionWeekOfYear, canSelectWeekOfYear week: DateComponents?) -> Bool {
            week?.pageWeek.map(of.allows) ?? false
        }

        func week(ofYearSelection selection: UICalendarSelectionWeekOfYear, didSelectWeekOfYear week: DateComponents?) {
            if let week = week?.pageWeek { of.at = week }
        }
    }
}

private extension DateComponents {
    var pageDay: Int? {
        guard let year, let month, let day else { return nil }
        return Moment.days(year, month, day)
    }

    var pageWeek: Int? {
        guard let yearForWeekOfYear, let weekOfYear else { return nil }
        return Moment.week(yearForWeekOfYear, weekOfYear)
    }
}

/// Months and times. What does not fit turns on to the nearest that does.
private struct Wheels: UIViewRepresentable {
    let field: Moment
    @Binding var at: Int
    var compact = false

    private var date: Date {
        if field.kind == .month {
            let year = Moment.floor(at, 12)
            return Date(timeIntervalSince1970: Double(Moment.days(1970 + year, at - year * 12 + 1, 1)) * 86_400)
        }
        return Date(timeIntervalSince1970: Double(Moment.floor(at, Moment.minute)) * 60)
    }

    private func picked(_ date: Date) -> Int {
        let minutes = Int((date.timeIntervalSince1970 / 60).rounded(.down))
        if field.kind == .month {
            let (year, month, _) = Moment.civil(Moment.floor(minutes, 24 * 60))
            return (year - 1970) * 12 + month - 1
        }
        return minutes * Moment.minute + at - Moment.floor(at, Moment.minute) * Moment.minute
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> UIDatePicker {
        let view = UIDatePicker()
        (view.calendar, view.timeZone, view.locale) = (.page, .gmt, .current)
        view.datePickerMode = field.kind == .month ? .yearAndMonth : .time
        view.preferredDatePickerStyle = compact ? .compact : .wheels
        view.minuteInterval = field.minutes
        view.date = date
        view.setContentHuggingPriority(.required, for: .vertical)
        if compact { view.setContentHuggingPriority(.required, for: .horizontal) }
        view.addTarget(context.coordinator, action: #selector(Coordinator.turned), for: .valueChanged)
        return view
    }

    func updateUIView(_ view: UIDatePicker, context: Context) {
        context.coordinator.of = self
        if picked(view.date) != at { view.setDate(date, animated: true) }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: UIDatePicker, context: Context) -> CGSize? {
        // The compact one is laid out as a wheel's empty line otherwise.
        let own = uiView.systemLayoutSizeFitting(UIView.layoutFittingCompressedSize)
        // Wheels would rather run off a small iPhone than get closer together.
        return compact ? own : CGSize(width: min(proposal.width ?? own.width, own.width), height: own.height)
    }

    final class Coordinator: NSObject {
        var of: Wheels
        init(_ of: Wheels) { self.of = of }

        @objc func turned(_ view: UIDatePicker) {
            let wanted = of.picked(view.date)
            of.at = of.field.fit(wanted)
            if of.at != wanted { view.setDate(of.date, animated: true) }
        }
    }
}
