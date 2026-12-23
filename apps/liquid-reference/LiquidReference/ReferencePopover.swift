import SwiftUI

// A glass button that shows a popover 200 by 100 points, on a phone too.
struct ReferencePopover: View {
    @State private var shown = false

    var body: some View {
        Button("Show") { shown = true }.buttonStyle(.glass).controlSize(.large)
            .popover(isPresented: $shown) {
                Text("Popover content").frame(width: 200, height: 100)
                    .presentationCompactAdaptation(.popover)
            }
    }
}
