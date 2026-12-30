import Foundation
import SkiffView
import Testing

@Suite struct SurfaceRecoveryTests {
    @Test func onlyTheVisiblePageRecoversAfterSeveralWebProcessesExit() {
        var pages = Array(repeating: SurfaceRecovery.none, count: 4)
        for index in pages.indices {
            pages[index].processTerminated()
            pages[index].processTerminated()
            let hidden = pages[index].next(visible: false)
            #expect(hidden == nil)
        }
        for index in pages.indices {
            let action = pages[index].next(visible: index == 2)
            #expect(action == (index == 2 ? .reload : nil))
        }
        let stillSelected = pages[2].next(visible: true)
        let switched = pages[0].next(visible: true)
        #expect(stillSelected == nil)
        #expect(switched == .reload)
    }

    @Test func hidingDuringBackoffPreservesTheDeadlineAndFailedURL() throws {
        let url = try #require(URL(string: "https://brief.localhost/report"))
        let now = ContinuousClock.now
        let deadline = now.advanced(by: .milliseconds(900))
        var page = SurfaceRecovery.retry(url, at: deadline)
        let scheduled = page.next(visible: true, now: now)
        #expect(scheduled == .wait(until: deadline))
        page.processTerminated()
        let hidden = page.next(visible: false, now: now)
        let restoredEarly = page.next(visible: true, now: now.advanced(by: .milliseconds(300)))
        #expect(hidden == nil)
        #expect(restoredEarly == .wait(until: deadline))
        let dueWhileHidden = page.next(visible: false, now: deadline)
        let visible = page.next(visible: true, now: deadline.advanced(by: .seconds(1)))
        #expect(dueWhileHidden == nil)
        #expect(visible == .load(url))
        #expect(page == .none)
    }

    @Test func newNavigationReplacesDeferredWorkAndClosingClearsIt() throws {
        let url = try #require(URL(string: "https://brief.localhost/next"))
        let now = ContinuousClock.now
        var page = SurfaceRecovery.reload
        page = .retry(url, at: now)
        let replacement = page.next(visible: true, now: now)
        #expect(replacement == .load(url))
        page.processTerminated()
        page = .none
        let afterClose = page.next(visible: true, now: now)
        #expect(afterClose == nil)
    }
}
