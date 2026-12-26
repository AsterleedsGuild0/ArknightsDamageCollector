#import "GameWindowLayout.h"
#import <UIKit/UIKit.h>

@interface DPSWindowContentController : UIViewController
@property(nonatomic, strong) UIViewController *contentController;
- (instancetype)initWithContentController:(UIViewController *)controller;
@end

@implementation DPSWindowContentController
- (instancetype)initWithContentController:(UIViewController *)controller {
    if ((self = [super initWithNibName:nil bundle:nil])) {
        _contentController = controller;
    }
    return self;
}

- (void)loadView {
    self.view = [[UIView alloc] initWithFrame:CGRectZero];
    self.view.backgroundColor = UIColor.blackColor;
    [self addChildViewController:self.contentController];
    UIView *content = self.contentController.view;
    content.translatesAutoresizingMaskIntoConstraints = NO;
    [self.view addSubview:content];
    UILayoutGuide *area = self.view.safeAreaLayoutGuide;
    [NSLayoutConstraint activateConstraints:@[
        [content.leadingAnchor constraintEqualToAnchor:area.leadingAnchor],
        [content.trailingAnchor constraintEqualToAnchor:area.trailingAnchor],
        [content.topAnchor constraintEqualToAnchor:area.topAnchor],
        [content.bottomAnchor constraintEqualToAnchor:area.bottomAnchor]
    ]];
    [self.contentController didMoveToParentViewController:self];
}

- (UIInterfaceOrientationMask)supportedInterfaceOrientations {
    return self.contentController.supportedInterfaceOrientations;
}

- (BOOL)shouldAutorotate {
    return self.contentController.shouldAutorotate;
}

- (UIViewController *)childViewControllerForStatusBarHidden {
    return self.contentController;
}

- (UIViewController *)childViewControllerForHomeIndicatorAutoHidden {
    return self.contentController;
}

- (void)viewSafeAreaInsetsDidChange {
    [super viewSafeAreaInsetsDidChange];
    fprintf(stderr, "DamageProbe: window_layout safe_area_top=%.1f bottom=%.1f\n",
            self.view.safeAreaInsets.top, self.view.safeAreaInsets.bottom);
}
@end

static void LayoutVisibleGameWindows(void) {
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (![scene isKindOfClass:UIWindowScene.class]) continue;
        for (UIWindow *window in ((UIWindowScene *)scene).windows) {
            UIViewController *root = window.rootViewController;
            if (window.hidden || window.windowLevel != UIWindowLevelNormal ||
                !root || root.presentedViewController || root.parentViewController ||
                [root isKindOfClass:DPSWindowContentController.class]) continue;
            fprintf(stderr, "DamageProbe: window_layout content=%s window=%.1fx%.1f\n",
                    NSStringFromClass(root.class).UTF8String,
                    window.bounds.size.width, window.bounds.size.height);
            window.rootViewController = [[DPSWindowContentController alloc] initWithContentController:root];
        }
    }
}

void InstallGameWindowLayout(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
        for (NSNotificationName name in @[UIWindowDidBecomeVisibleNotification,
                                          UIWindowDidBecomeKeyNotification,
                                          UIApplicationDidBecomeActiveNotification]) {
            [center addObserverForName:name object:nil queue:NSOperationQueue.mainQueue
                            usingBlock:^(__unused NSNotification *notification) {
                // Let UIKit finish its initial appearance transition before
                // moving the root into a child controller.
                dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 350 * NSEC_PER_MSEC),
                               dispatch_get_main_queue(), ^{ LayoutVisibleGameWindows(); });
            }];
        }
    });
}
