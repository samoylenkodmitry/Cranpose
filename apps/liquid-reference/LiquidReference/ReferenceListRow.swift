import SwiftUI
import UIKit

// Three table rows of the height, margins and separators that UIKit gives
// them. Variant 0 is a plain table 300 points wide and 1 one as wide as the
// screen; 2 and 3 are inset grouped tables of the same two widths, on the
// colors of their style.
struct ReferenceListRow: View {
    let variant: Int

    var body: some View {
        if variant == 4 {
            // One plain row of each width, for the margins that go with it.
            VStack(spacing: 0) {
                ForEach([320, 340, 350, 360, 370, 375, 380, 385, 390, 395, 402], id: \.self) { width in
                    ReferenceTable(style: .plain, rows: 1).frame(width: CGFloat(width), height: 54)
                }
            }
        } else {
            ReferenceTable(style: variant < 2 ? .plain : .insetGrouped, rows: 3)
                .frame(width: variant.isMultiple(of: 2) ? 300 : nil, height: 240)
        }
    }
}

private struct ReferenceTable: UIViewRepresentable {
    let style: UITableView.Style
    let rows: Int

    final class Coordinator: NSObject, UITableViewDataSource {
        let rows: Int
        init(rows: Int) { self.rows = rows }
        func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { rows }
        func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
            let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
            cell.textLabel?.text = "Content"
            if tableView.style == .plain { cell.backgroundColor = .clear }
            return cell
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator(rows: rows) }

    func makeUIView(context: Context) -> UITableView {
        let table = UITableView(frame: .zero, style: style)
        table.dataSource = context.coordinator
        table.isScrollEnabled = false
        table.contentInsetAdjustmentBehavior = .never
        if style == .plain { table.backgroundColor = .clear }
        return table
    }

    func updateUIView(_ uiView: UITableView, context: Context) {}
}
